use serde_json::json;

use crate::common::{Server, admin, get, post_score, two_players};

#[tokio::test]
async fn the_owner_api_needs_the_key() {
    let server = Server::start().await;
    let key = server.running.admin_key().to_string();
    for path in ["/admin/api/status", "/admin/api/scores"] {
        let none = admin(&server, "GET", path, None).await;
        assert_eq!(
            (none.status, none.headers["www-authenticate"].as_str()),
            (401, "Bearer")
        );
        assert_eq!(admin(&server, "GET", path, Some("wrong")).await.status, 401);
        assert_eq!(
            admin(&server, "GET", path, Some(&key[..key.len() - 1]))
                .await
                .status,
            401
        );
        assert_eq!(
            admin(&server, "GET", path, Some(&format!("{key}x")))
                .await
                .status,
            401
        );
        assert_eq!(admin(&server, "GET", path, Some(&key)).await.status, 200);
    }
    assert_eq!(
        admin(&server, "DELETE", "/admin/api/scores/1", None)
            .await
            .status,
        401
    );
    let no_cors = admin(&server, "GET", "/admin/api/status", Some(&key)).await;
    assert!(!no_cors.headers.contains_key("access-control-allow-origin"));
    assert_eq!(no_cors.headers["cache-control"], "no-store");
    server.stop().await;
}

#[tokio::test]
async fn wrong_keys_get_an_address_blocked_even_when_the_right_key_follows() {
    let server = Server::with(|config| config.failures_per_minute = 3).await;
    let key = server.running.admin_key().to_string();
    for _ in 0..3 {
        assert_eq!(
            admin(&server, "GET", "/admin/api/status", Some("guess"))
                .await
                .status,
            401
        );
    }
    let blocked = admin(&server, "GET", "/admin/api/status", Some(&key)).await;
    assert_eq!(blocked.status, 429);
    assert!(blocked.headers.contains_key("retry-after"));
    server.stop().await;
}

#[tokio::test]
async fn the_status_shows_rooms_and_use() {
    let server = Server::start().await;
    let key = server.running.admin_key().to_string();
    let (mut first, _, _second, _, code) = two_players(&server, "snake").await;
    first.send(json!({"t": "send", "data": 1})).await;
    first.next_of("msg").await;
    post_score(&server, "snake", "Calm Fox", json!(5)).await;
    let status = admin(&server, "GET", "/admin/api/status", Some(&key))
        .await
        .json();
    assert_eq!(status["rooms_open"], 1);
    assert_eq!(status["rooms"][0]["code"], code.as_str());
    assert_eq!(status["rooms"][0]["players"], 2);
    assert_eq!(status["rooms"][0]["here"], 2);
    assert_eq!(status["rooms"][0]["messages"], 1);
    assert_eq!(status["scores_stored"], 1);
    assert_eq!(status["since_start"]["joins"], 2);
    assert_eq!(status["since_start"]["scores"], 1);
    assert_eq!(status["games"], json!(["pong", "snake"]));
    let text = status.to_string();
    assert!(!text.contains(&key) && !text.contains("127.0.0.1"));
    server.stop().await;
}

#[tokio::test]
async fn scores_can_be_listed_and_removed() {
    let server = Server::start().await;
    let key = server.running.admin_key().to_string();
    for (name, value) in [("Calm Fox", 1), ("Brave Otter", 2), ("Calm Fox", 3)] {
        post_score(&server, "snake", name, json!(value)).await;
    }
    post_score(&server, "pong", "Calm Fox", json!(4)).await;
    let all = admin(&server, "GET", "/admin/api/scores?limit=3", Some(&key))
        .await
        .json();
    assert_eq!(all["scores"].as_array().unwrap().len(), 3);
    assert_eq!(all["scores"][0]["value"], 4);
    let rest = admin(
        &server,
        "GET",
        &format!("/admin/api/scores?limit=3&before={}", all["next"]),
        Some(&key),
    )
    .await
    .json();
    assert_eq!(rest["scores"].as_array().unwrap().len(), 1);
    let only = admin(&server, "GET", "/admin/api/scores?game=pong", Some(&key))
        .await
        .json();
    assert_eq!(only["scores"].as_array().unwrap().len(), 1);
    let id = all["scores"][1]["id"].as_i64().unwrap();
    assert_eq!(
        admin(
            &server,
            "DELETE",
            &format!("/admin/api/scores/{id}"),
            Some(&key)
        )
        .await
        .status,
        204
    );
    assert_eq!(
        admin(
            &server,
            "DELETE",
            &format!("/admin/api/scores/{id}"),
            Some(&key)
        )
        .await
        .status,
        404
    );
    assert_eq!(
        admin(&server, "DELETE", "/admin/api/scores/abc", Some(&key))
            .await
            .status,
        400
    );
    let top = get(&server, "/v1/games/snake/top").await.json();
    assert_eq!(top["scores"].as_array().unwrap().len(), 2);
    assert_eq!(
        admin(&server, "GET", "/admin/api/scores?limit=0", Some(&key))
            .await
            .status,
        400
    );
    assert_eq!(
        admin(&server, "GET", "/admin/api/scores?x=1", Some(&key))
            .await
            .status,
        400
    );
    server.stop().await;
}

#[tokio::test]
async fn the_owner_page_is_served_with_a_strict_policy() {
    let server = Server::start().await;
    for (path, kind) in [
        ("/admin", "text/html"),
        ("/admin/admin.css", "text/css"),
        ("/admin/admin.js", "text/javascript"),
    ] {
        let answer = get(&server, path).await;
        assert_eq!(answer.status, 200, "{path}");
        assert!(answer.headers["content-type"].starts_with(kind), "{path}");
        let policy = &answer.headers["content-security-policy"];
        assert!(
            policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'"),
            "{policy}"
        );
        assert!(!policy.contains("unsafe-inline") && !policy.contains("unsafe-eval"));
        assert_eq!(answer.headers["cross-origin-opener-policy"], "same-origin");
    }
    let page = get(&server, "/admin").await.body;
    assert!(!page.contains("<script>") && !page.contains(" style=") && !page.contains(" onclick="));
    assert!(!page.contains(server.running.admin_key()));
    server.stop().await;
}

#[tokio::test]
async fn the_server_counts_connections() {
    let server = Server::start().await;
    let _client = server.connect().await;
    let key = server.running.admin_key().to_string();
    let status = admin(&server, "GET", "/admin/api/status", Some(&key))
        .await
        .json();
    assert!(status["since_start"]["connections"].as_u64().unwrap() >= 2);
    server.stop().await;
}
