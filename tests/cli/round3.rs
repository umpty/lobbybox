use std::ffi::OsString;
use std::fs;
use std::time::Duration;

use rusqlite::Connection;
use serde_json::json;

use crate::common::{ORIGIN, Server, admin, get, post_score, temp_dir, two_players};

fn call(arguments: &[&str]) -> (u8, String, String) {
    let arguments: Vec<OsString> = std::iter::once("lobbybox")
        .chain(arguments.iter().copied())
        .map(OsString::from)
        .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = lobbybox::run(&arguments, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[tokio::test]
async fn numbered_messages_arrive_once_and_in_order_and_are_confirmed() {
    let server = Server::start().await;
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    first.send(json!({"t": "send", "n": 1, "data": "a"})).await;
    assert_eq!(first.next_of("ack").await["n"], 1);
    assert_eq!(second.next_of("msg").await["data"], "a");
    first.send(json!({"t": "send", "n": 1, "data": "a"})).await;
    assert_eq!(
        first.next_of("ack").await["n"],
        1,
        "a repeat is confirmed again"
    );
    first.send(json!({"t": "send", "n": 3, "data": "c"})).await;
    assert_eq!(
        first.next_of("error").await["type"],
        "again",
        "a gap is told, not passed on"
    );
    first.send(json!({"t": "send", "n": 2, "data": "b"})).await;
    first.send(json!({"t": "send", "n": 3, "data": "c"})).await;
    assert_eq!(second.next_of("msg").await["data"], "b");
    assert_eq!(second.next_of("msg").await["data"], "c");
    first.send(json!({"t": "send", "data": "plain"})).await;
    assert_eq!(
        second.next_of("msg").await["data"],
        "plain",
        "a message without a number still works"
    );
    server.stop().await;
}

#[tokio::test]
async fn numbers_go_on_across_a_new_connection() {
    let server = Server::start().await;
    let (mut first, one, mut second, _, code) = two_players(&server, "snake").await;
    first.send(json!({"t": "send", "n": 1, "data": "a"})).await;
    first.next_of("ack").await;
    second.next_of("msg").await;
    first.drop_connection();
    let mut again = server.connect().await;
    again
        .send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    again.next_of("joined").await;
    again.send(json!({"t": "send", "n": 1, "data": "a"})).await;
    assert_eq!(
        again.next_of("ack").await["n"],
        1,
        "what was sent before the break is not passed on twice"
    );
    again.send(json!({"t": "send", "n": 2, "data": "b"})).await;
    assert_eq!(second.next_of("msg").await["data"], "b");
    server.stop().await;
}

#[tokio::test]
async fn a_host_who_comes_back_is_host_again_and_the_friend_stays() {
    let server = Server::start().await;
    let (host, one, mut friend, two, code) = two_players(&server, "snake").await;
    host.drop_connection();
    assert_eq!(friend.next_of("host").await["id"], two["you"]);
    let mut again = server.connect().await;
    again
        .send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    let joined = again.next_of("joined").await;
    assert_eq!(joined["host"], one["you"]);
    assert_eq!(friend.next_of("host").await["id"], one["you"]);
    server.stop().await;
}

#[tokio::test]
async fn a_guest_who_comes_back_does_not_take_the_role_from_the_host() {
    let server = Server::start().await;
    let (_host, one, guest, two, code) = two_players(&server, "snake").await;
    guest.drop_connection();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut again = server.connect().await;
    again
        .send(json!({"t": "back", "game": "snake", "code": code, "secret": two["secret"]}))
        .await;
    assert_eq!(again.next_of("joined").await["host"], one["you"]);
    server.stop().await;
}

fn lock_database(dir: &std::path::Path) -> Connection {
    let conn = Connection::open(dir.join("lobbybox.db")).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    conn
}

#[tokio::test]
async fn a_database_that_cannot_be_written_is_said_on_the_owner_page_and_by_readyz() {
    let server = Server::start().await;
    let key = server.running.admin_key().to_string();
    assert_eq!(get(&server, "/readyz").await.status, 200);
    let lock = lock_database(&server.dir);
    assert_eq!(
        get(&server, "/readyz").await.status,
        503,
        "ready means that a write works"
    );
    assert_eq!(
        post_score(&server, "snake", "Calm Fox", json!(5))
            .await
            .status,
        503
    );
    for _ in 0..3 {
        let status = admin(&server, "GET", "/admin/api/status", Some(&key))
            .await
            .json();
        assert!(
            status["storage_failing_since"].is_string(),
            "the page is told: {status}"
        );
    }
    assert_eq!(get(&server, "/readyz").await.status, 503);
    lock.execute_batch("ROLLBACK").unwrap();
    drop(lock);
    assert_eq!(
        post_score(&server, "snake", "Calm Fox", json!(5))
            .await
            .status,
        201
    );
    let status = admin(&server, "GET", "/admin/api/status", Some(&key))
        .await
        .json();
    assert!(status["storage_failing_since"].is_null());
    assert_eq!(get(&server, "/readyz").await.status, 200);
    server.stop().await;
}

#[tokio::test]
async fn a_second_server_on_the_same_data_is_refused() {
    let server = Server::start().await;
    let games =
        std::collections::BTreeMap::from([("snake".to_string(), lobbybox::Rules::default())]);
    let mut config = lobbybox::Config::new(server.dir.clone(), games, vec![ORIGIN.to_string()]);
    config.listen = "127.0.0.1:0".parse().unwrap();
    let error = lobbybox::start(config).await.err().expect("refused");
    assert!(error.contains("already uses"), "{error}");
    server.stop().await;
}

#[test]
fn a_restore_over_a_damaged_database_waits_for_the_server_to_stop() {
    let data = temp_dir("damaged-running");
    let (mut child, address) = crate::persistence::start(&data);
    let posted = crate::common::http(
        address,
        "POST",
        "/v1/games/snake/scores",
        &[("Origin", ORIGIN), ("Content-Type", "application/json")],
        r#"{"name":"Calm Fox","value":41}"#,
    );
    assert_eq!(posted.status, 201);
    let backup = temp_dir("restore-backup").with_extension("db");
    let (code, _, err) = call(&[
        "backup",
        backup.to_str().unwrap(),
        "--data",
        data.to_str().unwrap(),
    ]);
    assert_eq!((code, err.as_str()), (0, ""));
    for name in ["lobbybox.db", "lobbybox.db-wal", "lobbybox.db-shm"] {
        if data.join(name).exists() {
            fs::write(
                data.join(name),
                b"this is not a database, but it is long enough to look like a file",
            )
            .unwrap();
        }
    }
    let before = fs::read(data.join("lobbybox.db")).unwrap();
    let (code, out, err) = call(&[
        "restore",
        backup.to_str().unwrap(),
        "--data",
        data.to_str().unwrap(),
        "--yes",
    ]);
    assert_eq!(code, 1, "out {out} err {err}");
    assert!(err.contains("stop the server"), "{err}");
    assert_eq!(
        fs::read(data.join("lobbybox.db")).unwrap(),
        before,
        "nothing was moved under a running server"
    );
    assert!(!fs::read_dir(&data).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("damaged")
    }));
    child.kill().unwrap();
    child.wait().unwrap();
    let (code, _, err) = call(&[
        "restore",
        backup.to_str().unwrap(),
        "--data",
        data.to_str().unwrap(),
        "--yes",
    ]);
    assert_eq!((code, err.as_str()), (0, ""));
    let (mut again, address) = crate::persistence::start(&data);
    let top = crate::common::http(
        address,
        "GET",
        "/v1/games/snake/top",
        &[("Origin", ORIGIN)],
        "",
    )
    .json();
    assert_eq!(
        top["scores"][0]["value"], 41,
        "the server that starts after the restore holds every score"
    );
    again.kill().unwrap();
    again.wait().unwrap();
    _ = fs::remove_file(backup);
    _ = fs::remove_dir_all(&data);
}

#[test]
fn a_database_of_a_newer_version_is_not_called_damaged() {
    let dir = temp_dir("newer-present");
    fs::create_dir_all(&dir).unwrap();
    let conn = Connection::open(dir.join("lobbybox.db")).unwrap();
    conn.execute_batch("CREATE TABLE scores (id INTEGER PRIMARY KEY, game TEXT NOT NULL, name TEXT NOT NULL, value INTEGER NOT NULL, at INTEGER NOT NULL) STRICT; PRAGMA user_version = 9").unwrap();
    drop(conn);
    let other = temp_dir("newer-source");
    fs::create_dir_all(&other).unwrap();
    let source = Connection::open(other.join("lobbybox.db")).unwrap();
    source.execute_batch("CREATE TABLE scores (id INTEGER PRIMARY KEY, game TEXT NOT NULL, name TEXT NOT NULL, value INTEGER NOT NULL, at INTEGER NOT NULL) STRICT; PRAGMA user_version = 1").unwrap();
    drop(source);
    let (code, _, err) = call(&[
        "restore",
        other.join("lobbybox.db").to_str().unwrap(),
        "--data",
        dir.to_str().unwrap(),
        "--yes",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("newer version"), "{err}");
    assert!(!fs::read_dir(&dir).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("damaged")
    }));
    _ = fs::remove_dir_all(&dir);
    _ = fs::remove_dir_all(&other);
}

#[test]
fn the_files_that_belong_to_a_damaged_database_move_with_it() {
    let dir = temp_dir("aside-wal");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("lobbybox.db"),
        b"this is not a database, but it is long enough to look like a file",
    )
    .unwrap();
    fs::write(dir.join("lobbybox.db-wal"), b"log of the damaged one").unwrap();
    let other = temp_dir("aside-source");
    fs::create_dir_all(&other).unwrap();
    Connection::open(other.join("lobbybox.db"))
        .unwrap()
        .execute_batch("CREATE TABLE scores (id INTEGER PRIMARY KEY, game TEXT NOT NULL, name TEXT NOT NULL, value INTEGER NOT NULL, at INTEGER NOT NULL) STRICT; PRAGMA user_version = 1")
        .unwrap();
    let (code, _, err) = call(&[
        "restore",
        other.join("lobbybox.db").to_str().unwrap(),
        "--data",
        dir.to_str().unwrap(),
        "--yes",
    ]);
    assert_eq!((code, err.as_str()), (0, ""));
    let names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .any(|name| name.contains("damaged") && name.ends_with("-wal")),
        "{names:?}"
    );
    assert!(
        !dir.join("lobbybox.db-wal").exists()
            || fs::read(dir.join("lobbybox.db-wal")).unwrap() != b"log of the damaged one"
    );
    _ = fs::remove_dir_all(&dir);
    _ = fs::remove_dir_all(&other);
}

fn behind(config: &mut lobbybox::Config, named: &str) {
    config.trust_proxy = vec![lobbybox::Network::parse(named).unwrap()];
}

#[tokio::test]
async fn a_forwarded_address_is_not_believed_when_another_proxy_is_the_one_named() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let server = Server::with(|config| {
        behind(config, "10.9.9.9");
        config.per_address = 2;
    })
    .await;
    let mut held = Vec::new();
    for number in 0..2 {
        let mut request = format!("ws://{}/v1/ws", server.addr())
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("origin", ORIGIN.parse().unwrap());
        request.headers_mut().insert(
            "x-forwarded-for",
            format!("203.0.113.{number}").parse().unwrap(),
        );
        held.push(tokio_tungstenite::connect_async(request).await.unwrap());
    }
    let mut request = format!("ws://{}/v1/ws", server.addr())
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("origin", ORIGIN.parse().unwrap());
    request
        .headers_mut()
        .insert("x-forwarded-for", "203.0.113.77".parse().unwrap());
    assert!(tokio_tungstenite::connect_async(request).await.is_err());
    server.stop().await;
}

#[tokio::test]
async fn the_owner_can_read_in_the_log_what_to_do_about_origins_and_proxies() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    lobbybox::capture_log();
    let server = Server::with(|config| config.per_address = 1).await;
    let refused = server.connect_as(Some("http://other.example")).await;
    assert!(refused.is_err());
    let mut request = format!("ws://{}/v1/ws", server.addr())
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("origin", ORIGIN.parse().unwrap());
    request
        .headers_mut()
        .insert("x-forwarded-for", "203.0.113.5".parse().unwrap());
    let _held = tokio_tungstenite::connect_async(request).await.unwrap();
    let second = server.connect_as(Some(ORIGIN)).await;
    assert!(
        second.is_err(),
        "the second connection of one address is refused"
    );
    let log = lobbybox::captured_log().join("\n");
    assert!(
        log.contains("not one given to --origin") && log.contains("other.example"),
        "{log}"
    );
    assert!(
        log.contains("X-Forwarded-For") && log.contains("--trust-proxy"),
        "{log}"
    );
    assert!(
        log.contains("a player was refused") && log.contains("--trust-proxy"),
        "{log}"
    );
    server.stop().await;
}

#[test]
fn the_defaults_keep_the_promises_of_the_readme() {
    let config = lobbybox::Config::new(
        std::path::PathBuf::from("/x"),
        std::collections::BTreeMap::new(),
        vec![],
    );
    assert!(config.strike_ban <= Duration::from_secs(10) && config.strike_ban < config.hold);
    assert!(config.ping_every <= Duration::from_secs(5));
    assert!(config.silence <= Duration::from_secs(15) && config.silence > config.ping_every);
    assert!(config.outbox >= 256);
    assert_eq!(config.hold, Duration::from_secs(60));
}
