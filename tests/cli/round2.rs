use std::time::Duration;

use rusqlite::Connection;
use serde_json::json;

use crate::common::{ORIGIN, Server, get, temp_dir, two_players};

#[tokio::test]
async fn a_restart_lets_everybody_behind_one_address_back_in() {
    let server = Server::start().await;
    for number in 0..13 {
        let mut player = server.connect().await;
        player
            .send(json!({"t": "back", "game": "snake", "code": "BCDF", "secret": format!("{number:048}")}))
            .await;
        assert_eq!(
            player.next().await["type"],
            "no_room",
            "return number {number}"
        );
    }
    let mut fresh = server.connect().await;
    assert_eq!(fresh.join("snake", json!({})).await["t"], "joined");
    assert_eq!(get(&server, "/lobby.js").await.status, 200);
    server.stop().await;
}

#[tokio::test]
async fn a_wrong_secret_in_a_room_that_exists_is_a_failed_guess() {
    let server = Server::with(|config| config.failures_per_minute = 3).await;
    let (_first, _, _second, _, code) = two_players(&server, "snake").await;
    for _ in 0..3 {
        let mut thief = server.connect().await;
        thief
            .send(json!({"t": "back", "game": "snake", "code": code, "secret": "x"}))
            .await;
        assert_eq!(thief.next().await["type"], "no_room");
    }
    let refused = server.connect_as(Some(ORIGIN)).await;
    assert!(refused.err().expect("refused").contains("429"));
    server.stop().await;
}

#[tokio::test]
async fn a_wrong_game_is_a_failed_guess() {
    let server = Server::with(|config| config.failures_per_minute = 3).await;
    for _ in 0..3 {
        let mut client = server.connect().await;
        assert_eq!(client.join("nope", json!({})).await["type"], "no_game");
    }
    let refused = server.connect_as(Some(ORIGIN)).await;
    assert!(refused.err().expect("refused").contains("429"));
    server.stop().await;
}

#[tokio::test]
async fn a_game_that_sends_every_frame_is_slowed_down_and_never_thrown_out() {
    let server = Server::with(|config| config.rate = 30).await;
    let (mut player, _, mut friend, _, _) = two_players(&server, "snake").await;
    let mut tick = tokio::time::interval(Duration::from_millis(16));
    let mut arrived = 0;
    for frame in 0..300 {
        tick.tick().await;
        assert!(
            player
                .try_send(json!({"t": "send", "data": {"x": frame}}))
                .await,
            "still connected at frame {frame}"
        );
        while let Ok(Some(Ok(_))) = tokio::time::timeout(
            Duration::from_millis(1),
            futures_util::StreamExt::next(&mut friend.socket),
        )
        .await
        {
            arrived += 1;
        }
    }
    assert!(
        arrived > 50,
        "the server passes on what the rate allows: {arrived}"
    );
    let mut again = server.connect().await;
    assert_eq!(
        again.join("snake", json!({})).await["t"],
        "joined",
        "the address is not turned away"
    );
    server.stop().await;
}

fn put_old_scores(dir: &std::path::Path, now: i64) {
    let conn = Connection::open(dir.join("lobbybox.db")).unwrap();
    for (name, age_days) in [("Old Fox", 30_i64), ("Ancient Fox", 400)] {
        conn.execute(
            "INSERT INTO scores (game, name, value, at) VALUES ('snake', ?1, 50, ?2)",
            rusqlite::params![name, now - age_days * 86_400],
        )
        .unwrap();
    }
}

fn now() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
}

#[tokio::test]
async fn the_list_over_http_honours_the_period() {
    let dir = temp_dir("period");
    let first = Server::in_dir(dir.clone(), |_| {}).await;
    first.stop_keeping_data().await;
    put_old_scores(&dir, now());
    let server = Server::in_dir(dir, |config| {
        config.games.get_mut("snake").unwrap().keep_days = 3650;
    })
    .await;
    let week = get(&server, "/v1/games/snake/top?days=7").await.json();
    assert_eq!(week["scores"], json!([]));
    let year = get(&server, "/v1/games/snake/top?days=60").await.json();
    assert_eq!(year["scores"].as_array().unwrap().len(), 1);
    let all = get(&server, "/v1/games/snake/top").await.json();
    assert_eq!(all["scores"].as_array().unwrap().len(), 2);
    server.stop().await;
}

#[tokio::test]
async fn the_running_server_removes_scores_older_than_the_game_keeps() {
    let dir = temp_dir("prune");
    let first = Server::in_dir(dir.clone(), |_| {}).await;
    first.stop_keeping_data().await;
    put_old_scores(&dir, now());
    let server = Server::in_dir(dir, |_| {}).await;
    let mut names = Vec::new();
    for _ in 0..50 {
        let all = get(&server, "/v1/games/snake/top").await.json();
        names = all["scores"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap().to_string())
            .collect();
        if names == ["Old Fox"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(names, ["Old Fox"]);
    server.stop().await;
}

fn behind_loopback(config: &mut lobbybox::Config) {
    config.trust_proxy = vec![lobbybox::Network::parse("127.0.0.1").unwrap()];
}

async fn connect_from(server: &Server, forwarded: &str) -> Result<crate::common::Client, String> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = format!("ws://{}/v1/ws", server.addr())
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("origin", ORIGIN.parse().unwrap());
    request
        .headers_mut()
        .insert("x-forwarded-for", forwarded.parse().unwrap());
    match tokio_tungstenite::connect_async(request).await {
        Ok((socket, _)) => Ok(crate::common::Client { socket }),
        Err(error) => Err(error.to_string()),
    }
}

#[tokio::test]
async fn behind_a_named_proxy_one_forwarded_address_keeps_at_most_the_allowed_connections() {
    let server = Server::with(|config| {
        behind_loopback(config);
        config.per_address = 4;
    })
    .await;
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(
            connect_from(&server, "203.0.113.7")
                .await
                .expect("within the limit"),
        );
    }
    let refused = connect_from(&server, "203.0.113.7").await;
    assert!(refused.err().expect("refused").contains("429"));
    assert!(
        connect_from(&server, "203.0.113.8").await.is_ok(),
        "another address is not affected"
    );
    drop(held);
    server.stop().await;
}

#[tokio::test]
async fn a_forwarded_address_from_a_peer_that_was_not_named_is_not_believed() {
    let server = Server::with(|config| config.per_address = 3).await;
    let mut held = Vec::new();
    for number in 0..3 {
        held.push(
            connect_from(&server, &format!("203.0.113.{number}"))
                .await
                .expect("within the limit"),
        );
    }
    let refused = connect_from(&server, "203.0.113.99").await;
    assert!(
        refused.err().expect("refused").contains("429"),
        "the header did not give a fresh address"
    );
    drop(held);
    server.stop().await;
}

#[tokio::test]
async fn limits_on_joins_use_the_forwarded_address_only_from_a_named_proxy() {
    let server = Server::with(|config| {
        behind_loopback(config);
        config.joins_per_minute = 1;
    })
    .await;
    let mut one = connect_from(&server, "203.0.113.1").await.unwrap();
    assert_eq!(one.join("snake", json!({})).await["t"], "joined");
    let mut two = connect_from(&server, "203.0.113.2").await.unwrap();
    assert_eq!(two.join("snake", json!({})).await["t"], "joined");
    let mut again = connect_from(&server, "203.0.113.1").await.unwrap();
    assert_eq!(again.join("snake", json!({})).await["type"], "too_fast");
    server.stop().await;
}

async fn present(server: &Server) -> u64 {
    let key = server.running.admin_key().to_string();
    let status = crate::common::admin(server, "GET", "/admin/api/status", Some(&key))
        .await
        .json();
    status["players_here"].as_u64().unwrap()
}

async fn wait_for(mut check: impl AsyncFnMut() -> bool) {
    for _ in 0..200 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the condition did not come true");
}

#[tokio::test]
async fn the_old_connection_of_a_player_who_came_back_closing_does_not_make_the_player_gone() {
    let server = Server::start().await;
    let (first, one, mut second, _, code) = two_players(&server, "snake").await;
    let mut replacement = server.connect().await;
    replacement
        .send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    assert_eq!(replacement.next().await["back"], true);
    first.drop_connection();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(present(&server).await, 2);
    replacement
        .send(json!({"t": "send", "data": "still here"}))
        .await;
    assert_eq!(second.next_of("msg").await["data"], "still here");
    server.stop().await;
}

#[tokio::test]
async fn a_player_who_came_back_is_not_removed_when_the_old_hold_would_have_ended() {
    let server = Server::with(|config| config.hold = Duration::from_secs(1)).await;
    let (first, one, mut second, _, code) = two_players(&server, "snake").await;
    first.drop_connection();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut again = server.connect().await;
    again
        .send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    assert_eq!(again.next().await["back"], true);
    tokio::time::sleep(Duration::from_millis(1700)).await;
    assert_eq!(present(&server).await, 2);
    again.send(json!({"t": "send", "data": 7})).await;
    assert_eq!(second.next_of("msg").await["data"], 7);
    server.stop().await;
}

#[tokio::test]
async fn the_server_pings_so_that_a_quiet_connection_is_still_known_to_be_there() {
    let server = Server::with(|config| config.ping_every = Duration::from_millis(200)).await;
    let mut client = server.connect().await;
    client.join("snake", json!({})).await;
    let mut pings = 0;
    for _ in 0..10 {
        if let Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Ping(_)))) =
            tokio::time::timeout(
                Duration::from_secs(3),
                futures_util::StreamExt::next(&mut client.socket),
            )
            .await
        {
            pings += 1;
        }
        if pings >= 2 {
            break;
        }
    }
    assert!(pings >= 2, "pings seen: {pings}");
    server.stop().await;
}

#[tokio::test]
async fn a_connection_that_goes_silent_is_noticed_and_the_host_role_moves() {
    let server = Server::with(|config| {
        config.ping_every = Duration::from_millis(200);
        config.silence = Duration::from_millis(900);
    })
    .await;
    let (_silent, one, mut second, two, _) = two_players(&server, "snake").await;
    assert_eq!(second.next_of("away").await["id"], one["you"]);
    assert_eq!(second.next_of("host").await["id"], two["you"]);
    server.stop().await;
}

#[tokio::test]
async fn a_slow_reader_is_let_go_after_the_write_timeout() {
    let server = Server::with(|config| {
        config.outbox = 16;
        config.rate = 10_000;
        config.bytes_per_second = 1 << 30;
        config.room_rate = 100_000;
        config.write_timeout = Duration::from_millis(700);
        config.silence = Duration::from_secs(600);
    })
    .await;
    let (mut sender, _, mut reader, _, code) = two_players(&server, "snake").await;
    let mut sleeper = server.connect().await;
    sleeper.join("snake", json!({"code": code})).await;
    let key = server.running.admin_key().to_string();
    let big = "x".repeat(15_000);
    let mut dropped = false;
    for number in 0..4000 {
        sender
            .send(json!({"t": "send", "data": {"n": number, "pad": big}}))
            .await;
        if number % 5 == 0 {
            for client in [&mut reader, &mut sender] {
                while let Ok(Some(Ok(_))) = tokio::time::timeout(
                    Duration::from_millis(1),
                    futures_util::StreamExt::next(&mut client.socket),
                )
                .await
                {}
            }
        }
        if number % 100 == 99 {
            let status = crate::common::admin(&server, "GET", "/admin/api/status", Some(&key))
                .await
                .json();
            if status["sockets"] == 2 {
                dropped = true;
                break;
            }
        }
    }
    if !dropped {
        wait_for(async || {
            let status = crate::common::admin(&server, "GET", "/admin/api/status", Some(&key))
                .await
                .json();
            status["sockets"] == 2
        })
        .await;
    }
    server.stop().await;
}

#[tokio::test]
async fn a_room_that_gets_too_many_messages_says_so() {
    let server = Server::with(|config| config.room_rate = 5).await;
    let (mut first, _, _second, _, _) = two_players(&server, "snake").await;
    for number in 0..40 {
        first.send(json!({"t": "send", "data": number})).await;
    }
    assert_eq!(first.next_of("error").await["type"], "busy");
    server.stop().await;
}

#[test]
fn the_start_names_a_bad_proxy_and_the_owner_key_can_be_read_in_a_container() {
    let dir = temp_dir("keycmd");
    let data = dir.to_str().unwrap();
    let args = |extra: &[&str]| {
        let mut all: Vec<std::ffi::OsString> = vec!["lobbybox".into()];
        all.extend(extra.iter().map(std::ffi::OsString::from));
        all
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = lobbybox::run(
        &args(&[
            "serve",
            "--game",
            "snake",
            "--origin",
            "https://a.example",
            "--data",
            data,
            "--trust-proxy",
            "nonsense",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(code, 1);
    assert!(String::from_utf8(err).unwrap().contains("not an address"));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(
        lobbybox::run(&args(&["admin-key", "--data", data]), &mut out, &mut err),
        0
    );
    let first = String::from_utf8(out).unwrap();
    assert_eq!(first.trim().len(), 64);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(
        lobbybox::run(&args(&["admin-key", "--data", data]), &mut out, &mut err),
        0
    );
    assert_eq!(
        String::from_utf8(out).unwrap(),
        first,
        "the same key every time"
    );
    _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_client_that_went_far_too_fast_is_turned_away_briefly_and_gets_back_in() {
    let server = Server::with(|config| {
        config.rate = 5;
        config.strike_ban = Duration::from_millis(800);
    })
    .await;
    let mut flooder = server.connect().await;
    flooder.join("snake", json!({})).await;
    for number in 0..2000 {
        if !flooder.try_send(json!({"t": "send", "data": number})).await {
            break;
        }
    }
    assert!(flooder.closed().await);
    assert!(
        server.connect_as(Some(ORIGIN)).await.is_err(),
        "turned away at first"
    );
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let mut again = server.connect().await;
    assert_eq!(
        again.join("snake", json!({})).await["t"],
        "joined",
        "and back in after the ban"
    );
    server.stop().await;
}
