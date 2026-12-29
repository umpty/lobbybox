use std::fs;

use serde_json::json;

use crate::common::{ORIGIN, Server, get, http_async, post_raw, post_score, two_players};

#[tokio::test]
async fn scores_are_stored_ranked_and_listed_best_per_name() {
    let server = Server::start().await;
    let first = post_score(&server, "snake", "Calm Fox", json!(100)).await;
    assert_eq!(
        (first.status, first.json()["rank"].clone()),
        (201, json!(1))
    );
    let second = post_score(&server, "snake", "Brave Otter", json!(300)).await;
    assert_eq!(second.json()["rank"], 1);
    let third = post_score(&server, "snake", "Calm Fox", json!(200)).await;
    assert_eq!(third.json()["rank"], 2);
    let top = get(&server, "/v1/games/snake/top?days=7").await;
    assert_eq!(top.status, 200);
    let list = top.json();
    let seen: Vec<_> = list["scores"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["value"].as_i64().unwrap()))
        .collect();
    assert_eq!(seen, [("Brave Otter", 300), ("Calm Fox", 200)]);
    assert!(list["scores"][0]["at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(
        get(&server, "/v1/games/pong/top").await.json()["scores"],
        json!([])
    );
    let paged = get(&server, "/v1/games/snake/top?limit=1").await.json();
    assert_eq!(paged["scores"].as_array().unwrap().len(), 1);
    let rest = get(
        &server,
        &format!(
            "/v1/games/snake/top?limit=1&cursor={}",
            paged["next"].as_str().unwrap()
        ),
    )
    .await
    .json();
    assert_eq!(rest["scores"][0]["name"], "Calm Fox");
    assert_eq!(rest["next"], json!(null));
    server.stop().await;
}

#[tokio::test]
async fn the_rules_of_the_game_refuse_what_cannot_be_real() {
    let server = Server::with(|config| {
        config.games.insert(
            "snake".into(),
            lobbybox::parse_rules("[snake]\nmin = 0\nmax = 5000\nper_minute = 3\n")
                .unwrap()
                .remove("snake")
                .unwrap(),
        );
    })
    .await;
    let low = post_score(&server, "snake", "Calm Fox", json!(-1)).await;
    assert_eq!(
        (low.status, low.json()["code"].clone()),
        (422, json!("score_low"))
    );
    let high = post_score(&server, "snake", "Calm Fox", json!(5001)).await;
    assert_eq!(
        (high.status, high.json()["code"].clone()),
        (422, json!("score_high"))
    );
    for value in [1, 2, 3] {
        assert_eq!(
            post_score(&server, "snake", "Calm Fox", json!(value))
                .await
                .status,
            201
        );
    }
    let many = post_score(&server, "snake", "Calm Fox", json!(4)).await;
    assert_eq!(many.status, 429);
    assert_eq!(many.headers["retry-after"], "60");
    assert_eq!(
        post_score(&server, "snake", "Brave Otter", json!(9))
            .await
            .status,
        201
    );
    let repeat = post_score(&server, "snake", "Brave Otter", json!(9)).await;
    assert_eq!(
        (repeat.status, repeat.json()["code"].clone()),
        (409, json!("score_repeat"))
    );
    server.stop().await;
}

#[tokio::test]
async fn a_score_needs_a_proper_request() {
    let server = Server::start().await;
    for (body, status) in [
        ("", 400),
        ("{}", 400),
        ("[]", 400),
        (r#"{"name":"Calm Fox"}"#, 400),
        (r#"{"name":"Calm Fox","value":"5"}"#, 400),
        (r#"{"name":"Calm Fox","value":1.5}"#, 400),
        (r#"{"name":"Calm Fox","value":1e3}"#, 400),
        (r#"{"name":"Calm Fox","value":99999999999999999999}"#, 400),
        (r#"{"name":"Calm Fox","value":5,"extra":1}"#, 400),
        (r#"{"name":"Ann","value":5}"#, 422),
        (r#"{"name":"Calm Fox","value":null}"#, 400),
    ] {
        let answer = post_raw(&server, "snake", body).await;
        assert_eq!(answer.status, status, "{body}");
        assert_eq!(
            answer.headers["content-type"], "application/problem+json",
            "{body}"
        );
    }
    let big = post_raw(
        &server,
        "snake",
        &format!(
            r#"{{"name":"Calm Fox","value":5,"pad":"{}"}}"#,
            "x".repeat(5000)
        ),
    )
    .await;
    assert_eq!(big.status, 413);
    assert_eq!(big.headers["content-type"], "application/problem+json");
    assert_eq!(
        post_score(&server, "nope", "Calm Fox", json!(5))
            .await
            .status,
        404
    );
    server.stop().await;
}

#[tokio::test]
async fn a_score_must_come_with_json_and_from_an_allowed_origin() {
    let server = Server::start().await;
    let body = r#"{"name":"Calm Fox","value":5}"#.to_string();
    let path = "/v1/games/snake/scores".to_string();
    let send = |headers: Vec<(&str, &str)>| {
        let headers = headers
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        http_async(server.addr(), "POST", path.clone(), headers, body.clone())
    };
    assert_eq!(
        send(vec![("Content-Type", "application/json")])
            .await
            .status,
        403
    );
    assert_eq!(
        send(vec![
            ("Origin", "http://evil.test"),
            ("Content-Type", "application/json")
        ])
        .await
        .status,
        403
    );
    assert_eq!(
        send(vec![("Origin", ORIGIN), ("Content-Type", "text/plain")])
            .await
            .status,
        415
    );
    assert_eq!(send(vec![("Origin", ORIGIN)]).await.status, 415);
    assert_eq!(
        send(vec![
            ("Origin", ORIGIN),
            ("Content-Type", "application/json; charset=utf-8")
        ])
        .await
        .status,
        201
    );
    server.stop().await;
}

#[tokio::test]
async fn names_on_scores_follow_the_name_rules() {
    let server = Server::start().await;
    assert_eq!(
        post_score(&server, "snake", "Ann", json!(5)).await.status,
        422
    );
    server.stop().await;
    let server = Server::with(|config| config.free_names = true).await;
    assert_eq!(
        post_score(&server, "snake", "Ann", json!(5)).await.status,
        201
    );
    assert_eq!(
        post_score(&server, "snake", "http://x", json!(5))
            .await
            .status,
        422
    );
    assert_eq!(
        post_score(&server, "snake", "a\nb", json!(5)).await.status,
        422
    );
    server.stop().await;
}

#[tokio::test]
async fn too_many_scores_from_one_address_are_refused_with_a_wait() {
    let server = Server::with(|config| config.scores_per_minute = 2).await;
    for value in [1, 2] {
        assert_eq!(
            post_score(&server, "snake", "Calm Fox", json!(value))
                .await
                .status,
            201
        );
    }
    let refused = post_score(&server, "snake", "Brave Otter", json!(3)).await;
    assert_eq!(refused.status, 429);
    assert!(refused.headers["retry-after"].parse::<u64>().unwrap() > 0);
    server.stop().await;
}

#[tokio::test]
async fn pages_may_read_with_their_origin_and_no_other() {
    let server = Server::start().await;
    let allowed = get(&server, "/v1/games/snake/top").await;
    assert_eq!(allowed.headers["access-control-allow-origin"], ORIGIN);
    assert_eq!(allowed.headers["vary"], "Origin");
    let other = http_async(
        server.addr(),
        "GET",
        "/v1/games/snake/top".into(),
        vec![("Origin".into(), "http://evil.test".into())],
        String::new(),
    )
    .await;
    assert_eq!(other.status, 200);
    assert!(!other.headers.contains_key("access-control-allow-origin"));
    let preflight = http_async(
        server.addr(),
        "OPTIONS",
        "/v1/games/snake/scores".into(),
        vec![
            ("Origin".into(), ORIGIN.into()),
            ("Access-Control-Request-Method".into(), "POST".into()),
        ],
        String::new(),
    )
    .await;
    assert_eq!(preflight.status, 204);
    assert_eq!(preflight.headers["access-control-allow-origin"], ORIGIN);
    assert!(preflight.headers["access-control-allow-methods"].contains("POST"));
    assert_eq!(
        preflight.headers["access-control-allow-headers"],
        "content-type"
    );
    let evil = http_async(
        server.addr(),
        "OPTIONS",
        "/v1/games/snake/scores".into(),
        vec![("Origin".into(), "http://evil.test".into())],
        String::new(),
    )
    .await;
    assert!(!evil.headers.contains_key("access-control-allow-origin"));
    server.stop().await;
}

#[tokio::test]
async fn the_database_holds_no_address_and_a_room_leaves_no_file() {
    let server = Server::start().await;
    let (mut a, _, _b, _, _) = two_players(&server, "snake").await;
    a.send(json!({"t": "send", "data": "hello"})).await;
    post_score(&server, "snake", "Calm Fox", json!(7)).await;
    let before: Vec<_> = fs::read_dir(&server.dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    for entry in fs::read_dir(&server.dir).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("127.0.0.1") && !text.contains("::1") && !text.contains("hello"));
    }
    drop(a);
    let after: Vec<_> = fs::read_dir(&server.dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(before.len(), after.len());
    let names: Vec<String> = after
        .iter()
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .all(|n| n.starts_with("lobbybox.db") || n == "admin.key" || n == "lobbybox.lock"),
        "{names:?}"
    );
    server.stop().await;
}

#[tokio::test]
async fn bad_queries_are_refused_in_one_shape() {
    let server = Server::start().await;
    for path in [
        "/v1/games/snake/top?days=0",
        "/v1/games/snake/top?days=99999",
        "/v1/games/snake/top?limit=0",
        "/v1/games/snake/top?limit=101",
        "/v1/games/snake/top?cursor=abc",
        "/v1/games/snake/top?cursor=99999",
        "/v1/games/snake/top?x=1",
    ] {
        let answer = get(&server, path).await;
        assert_eq!(answer.status, 400, "{path}");
        assert_eq!(answer.json()["code"], "query", "{path}");
    }
    let missing = get(&server, "/nothing").await;
    assert_eq!(
        (missing.status, missing.json()["code"].clone()),
        (404, json!("not_found"))
    );
    let wrong = http_async(
        server.addr(),
        "DELETE",
        "/v1/games/snake/top".into(),
        vec![],
        String::new(),
    )
    .await;
    assert_eq!(wrong.status, 405);
    assert_eq!(wrong.headers["content-type"], "application/problem+json");
    server.stop().await;
}

#[tokio::test]
async fn every_answer_carries_the_safety_headers() {
    let server = Server::start().await;
    for path in ["/healthz", "/v1/name", "/lobby.js", "/nothing", "/admin"] {
        let answer = get(&server, path).await;
        assert_eq!(
            answer.headers["x-content-type-options"], "nosniff",
            "{path}"
        );
        assert_eq!(answer.headers["referrer-policy"], "no-referrer", "{path}");
        assert!(
            answer.headers["strict-transport-security"].starts_with("max-age="),
            "{path}"
        );
        assert!(
            !answer.headers["strict-transport-security"].contains("includeSubDomains"),
            "{path}"
        );
    }
    let script = get(&server, "/lobby.js").await;
    assert!(script.headers["content-type"].starts_with("text/javascript"));
    assert_eq!(
        script.headers["cross-origin-resource-policy"],
        "cross-origin"
    );
    assert!(script.body.contains("lobby"));
    let name = get(&server, "/v1/name").await.json();
    assert_eq!(name["name"].as_str().unwrap().split(' ').count(), 2);
    server.stop().await;
}
