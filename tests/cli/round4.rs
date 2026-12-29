use std::ffi::OsString;
use std::fs;
use std::time::Duration;

use serde_json::json;

use crate::common::{ORIGIN, Server, admin, get, temp_dir, two_players, within};

#[tokio::test]
async fn the_server_says_where_the_numbers_stand_when_a_player_comes_back() {
    let server = Server::start().await;
    let (mut first, one, mut second, _, code) = two_players(&server, "snake").await;
    for n in 1..=3 {
        first.send(json!({"t": "send", "n": n, "data": n})).await;
        first.next_of("ack").await;
        second.next_of("msg").await;
    }
    first.drop_connection();
    let mut again = server.connect().await;
    again
        .send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    let joined = again.next_of("joined").await;
    assert_eq!(joined["last_n"], 3);
    assert_eq!(joined["max"], 16384);
    assert_eq!(joined["sleep"], 1800);
    server.stop().await;
}

#[tokio::test]
async fn a_message_that_is_refused_for_good_uses_up_its_number_and_the_next_goes_on() {
    let server = Server::start().await;
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    first
        .send(json!({"t": "send", "n": 1, "data": "see www.example.org"}))
        .await;
    let refused = first.next_of("refused").await;
    assert_eq!(
        (refused["n"].as_u64(), refused["type"].as_str()),
        (Some(1), Some("link"))
    );
    first
        .send(json!({"t": "send", "n": 2, "data": "a move"}))
        .await;
    assert_eq!(first.next_of("ack").await["n"], 2);
    assert_eq!(
        second.next_of("msg").await["data"],
        "a move",
        "the refused message was not passed on"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_replaced_connection_is_told_so() {
    let server = Server::start().await;
    let (mut old, one, _second, _, code) = two_players(&server, "snake").await;
    let mut newest = server.connect().await;
    newest
        .send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    assert_eq!(newest.next_of("joined").await["back"], true);
    old.next_of("replaced").await;
    assert!(old.closed().await);
    server.stop().await;
}

#[tokio::test]
async fn a_room_waits_for_its_people_and_the_maker_gets_the_place_back() {
    let server = Server::with(|config| {
        config.hold = Duration::from_secs(1);
        config.sleep = Duration::from_secs(30);
    })
    .await;
    let mut maker = server.connect().await;
    let one = maker.join("snake", json!({})).await;
    let code = one["code"].as_str().unwrap().to_string();
    maker.drop_connection();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let mut friend = server.connect().await;
    let joined = friend.join("snake", json!({"code": code})).await;
    assert_eq!(
        joined["t"], "joined",
        "the friend gets in after the hold has passed: {joined}"
    );
    assert_eq!(joined["players"].as_array().unwrap().len(), 2);
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let mut back = server.connect().await;
    back.send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    let again = back.next().await;
    assert_eq!(
        (
            again["t"].as_str(),
            again["you"].clone(),
            again["host"].clone()
        ),
        (Some("joined"), one["you"].clone(), one["you"].clone())
    );
    server.stop().await;
}

#[tokio::test]
async fn a_room_that_nobody_comes_back_to_is_gone_after_the_sleep() {
    let server = Server::with(|config| {
        config.hold = Duration::from_secs(1);
        config.sleep = Duration::from_secs(2);
    })
    .await;
    let mut maker = server.connect().await;
    let code = maker.join("snake", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_string();
    maker.drop_connection();
    tokio::time::sleep(Duration::from_millis(3500)).await;
    let mut late = server.connect().await;
    assert_eq!(
        late.join("snake", json!({"code": code})).await["type"],
        "no_room"
    );
    server.stop().await;
}

#[tokio::test]
async fn when_too_many_rooms_sleep_the_oldest_go_first() {
    let server = Server::with(|config| {
        config.max_sleeping = 2;
        config.sleep = Duration::from_secs(60);
    })
    .await;
    let mut codes = Vec::new();
    for _ in 0..3 {
        let mut maker = server.connect().await;
        codes.push(
            maker.join("snake", json!({})).await["code"]
                .as_str()
                .unwrap()
                .to_string(),
        );
        maker.drop_connection();
        tokio::time::sleep(Duration::from_millis(1200)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut probe = server.connect().await;
    assert_eq!(
        probe.join("snake", json!({"code": codes[0]})).await["type"],
        "no_room",
        "the oldest went first"
    );
    for code in &codes[1..] {
        let mut probe = server.connect().await;
        assert_eq!(
            probe.join("snake", json!({"code": code})).await["t"],
            "joined"
        );
    }
    let key = server.running.admin_key().to_string();
    let status = admin(&server, "GET", "/admin/api/status", Some(&key))
        .await
        .json();
    assert!(status["rooms_asleep"].is_number());
    server.stop().await;
}

#[tokio::test]
async fn every_message_over_the_rate_is_told_to_the_sender() {
    let server = Server::with(|config| config.rate = 5).await;
    let (mut first, _, _second, _, _) = two_players(&server, "snake").await;
    for number in 0..40 {
        first.send(json!({"t": "send", "data": number})).await;
    }
    let mut told = 0;
    while let Ok(value) = tokio::time::timeout(Duration::from_millis(700), first.next()).await {
        if value["type"] == "rate" {
            told += 1;
        }
    }
    assert!(
        told >= 15,
        "a message that is dropped is told each time: {told}"
    );
    server.stop().await;
}

#[tokio::test]
async fn every_accepted_connection_has_its_small_packets_sent_at_once() {
    let server = Server::start().await;
    let _a = server.connect().await;
    let _b = server.connect().await;
    let key = server.running.admin_key().to_string();
    let status = admin(&server, "GET", "/admin/api/status", Some(&key))
        .await
        .json();
    let connections = status["since_start"]["connections"].as_u64().unwrap();
    assert!(connections >= 3);
    assert_eq!(
        status["since_start"]["tuned"].as_u64().unwrap(),
        connections
    );
    server.stop().await;
}

#[test]
fn an_empty_database_is_damaged_and_not_newer() {
    let dir = temp_dir("empty-present");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("lobbybox.db"), b"").unwrap();
    let other = temp_dir("empty-source");
    fs::create_dir_all(&other).unwrap();
    rusqlite::Connection::open(other.join("lobbybox.db"))
        .unwrap()
        .execute_batch("CREATE TABLE scores (id INTEGER PRIMARY KEY, game TEXT NOT NULL, name TEXT NOT NULL, value INTEGER NOT NULL, at INTEGER NOT NULL) STRICT; PRAGMA user_version = 1")
        .unwrap();
    let arguments: Vec<OsString> = [
        "lobbybox",
        "restore",
        other.join("lobbybox.db").to_str().unwrap(),
        "--data",
        dir.to_str().unwrap(),
        "--yes",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(
        lobbybox::run(&arguments, &mut out, &mut err),
        0,
        "{}",
        String::from_utf8_lossy(&err)
    );
    assert!(String::from_utf8(out).unwrap().contains("damaged"));
    _ = fs::remove_dir_all(&dir);
    _ = fs::remove_dir_all(&other);
}

fn compose() -> (String, String) {
    let readme = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")).unwrap();
    let block = readme
        .split("```yaml\n")
        .nth(1)
        .expect("a compose file in the README")
        .split("```")
        .next()
        .unwrap()
        .to_string();
    let subnet = block
        .lines()
        .find_map(|line| line.trim().strip_prefix("- subnet: "))
        .expect("a fixed subnet")
        .trim()
        .to_string();
    let trust = block
        .split("\"--trust-proxy\", \"")
        .nth(1)
        .expect("a --trust-proxy in the command")
        .split('"')
        .next()
        .unwrap()
        .to_string();
    (subnet, trust)
}

#[tokio::test]
async fn the_compose_file_of_the_readme_trusts_its_own_network_and_players_have_their_own_limit() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let (subnet, trust) = compose();
    let net = lobbybox::Network::parse(&trust).unwrap();
    let (base, bits) = subnet.split_once('/').unwrap();
    assert!(
        trust == subnet
            || bits.parse::<u8>().unwrap()
                >= trust.split_once('/').unwrap().1.parse::<u8>().unwrap(),
        "{trust} covers {subnet}"
    );
    let octets: Vec<u8> = base.split('.').map(|part| part.parse().unwrap()).collect();
    for last in [1_u8, 2, 200] {
        let address: std::net::IpAddr = format!("{}.{}.{}.{last}", octets[0], octets[1], octets[2])
            .parse()
            .unwrap();
        assert!(
            net.contains(address),
            "{address} is inside the network that the file names"
        );
    }
    assert!(
        !net.contains("192.168.112.5".parse().unwrap()),
        "not the networks that Docker hands out elsewhere"
    );
    let server = Server::with(|config| {
        config.trust_proxy = vec![net, lobbybox::Network::parse("127.0.0.1").unwrap()];
        config.per_address = 2;
    })
    .await;
    let connect = |forwarded: String| {
        let addr = server.addr();
        async move {
            let mut request = format!("ws://{addr}/v1/ws").into_client_request().unwrap();
            request
                .headers_mut()
                .insert("origin", ORIGIN.parse().unwrap());
            request
                .headers_mut()
                .insert("x-forwarded-for", forwarded.parse().unwrap());
            tokio_tungstenite::connect_async(request).await
        }
    };
    let mut held = Vec::new();
    for _ in 0..2 {
        held.push(connect("203.0.113.1".to_string()).await.unwrap());
    }
    assert!(
        connect("203.0.113.1".to_string()).await.is_err(),
        "the first player is at the limit"
    );
    held.push(connect("203.0.113.2".to_string()).await.unwrap());
    assert_eq!(get(&server, "/healthz").await.status, 200);
    server.stop().await;
}

#[tokio::test]
async fn a_public_room_with_nobody_in_it_is_not_listed() {
    let server = Server::start().await;
    let mut maker = server.connect().await;
    maker.join("snake", json!({"public": true})).await;
    maker.drop_connection();
    within("the sleeping room leaving the list", async {
        while get(&server, "/v1/games/snake/rooms").await.json()["rooms"] != json!([]) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    server.stop().await;
}

#[tokio::test]
async fn sleeping_rooms_make_way_for_the_next_room_of_their_address_oldest_first() {
    let server = Server::with(|config| config.rooms_per_address = 2).await;
    let mut codes = Vec::new();
    for _ in 0..2 {
        let mut maker = server.connect().await;
        codes.push(
            maker.join("snake", json!({})).await["code"]
                .as_str()
                .unwrap()
                .to_string(),
        );
        maker.drop_connection();
        tokio::time::sleep(Duration::from_millis(1200)).await;
    }
    let mut third = server.connect().await;
    assert_eq!(
        third.join("snake", json!({})).await["t"],
        "joined",
        "a sleeping room made way"
    );
    let mut oldest = server.connect().await;
    assert_eq!(
        oldest.join("snake", json!({"code": codes[0]})).await["type"],
        "no_room"
    );
    let mut newer = server.connect().await;
    assert_eq!(
        newer.join("snake", json!({"code": codes[1]})).await["t"],
        "joined",
        "only one made way"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_full_table_takes_the_place_of_the_room_that_sleeps_longest() {
    let server = Server::with(|config| config.max_rooms = 1).await;
    let mut maker = server.connect().await;
    let code = maker.join("snake", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_string();
    maker.drop_connection();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let mut next = server.connect().await;
    assert_eq!(next.join("snake", json!({})).await["t"], "joined");
    let mut late = server.connect().await;
    assert_eq!(
        late.join("snake", json!({"code": code})).await["type"],
        "no_room"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_message_to_a_player_who_is_not_there_comes_back_with_its_number() {
    let server = Server::start().await;
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    first
        .send(json!({"t": "send", "n": 1, "to": 99, "data": "x"}))
        .await;
    let refused = first.next_of("refused").await;
    assert_eq!(
        (refused["n"].as_u64(), refused["type"].as_str()),
        (Some(1), Some("no_player"))
    );
    first.send(json!({"t": "send", "n": 2, "data": "y"})).await;
    assert_eq!(second.next_of("msg").await["data"], "y");
    server.stop().await;
}

#[tokio::test]
async fn links_that_are_refused_do_not_get_a_player_thrown_out() {
    let server = Server::start().await;
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    for n in 1..=30 {
        first
            .send(json!({"t": "send", "n": n, "data": "www.example.org"}))
            .await;
    }
    for _ in 0..30 {
        first
            .send(json!({"t": "send", "data": "www.example.org"}))
            .await;
    }
    first
        .send(json!({"t": "send", "n": 31, "data": "still here"}))
        .await;
    assert_eq!(second.next_of("msg").await["data"], "still here");
    server.stop().await;
}

#[test]
fn the_command_of_the_readme_starts_the_example_game_as_it_stands() {
    use std::io::{BufRead, BufReader};
    let root = env!("CARGO_MANIFEST_DIR");
    let readme = fs::read_to_string(format!("{root}/README.md")).unwrap();
    let command = readme
        .split('`')
        .find(|part| {
            part.starts_with("lobbybox serve") && part.contains("--rules example/rules.toml")
        })
        .expect("the README names the command of the example");
    let data = temp_dir("example");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_lobbybox"))
        .args(command.split_whitespace().skip(1))
        .args(["--listen", "127.0.0.1:0", "--data"])
        .arg(&data)
        .current_dir(root)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the program starts");
    let mut line = String::new();
    BufReader::new(child.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    _ = fs::remove_dir_all(&data);
    assert!(line.starts_with("listening "), "{line}");
}
