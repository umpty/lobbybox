use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::common::{ORIGIN, Server, get, http_async, two_players};

#[tokio::test]
async fn a_wrong_or_missing_origin_cannot_connect() {
    let server = Server::start().await;
    for origin in [
        None,
        Some("http://evil.test"),
        Some("null"),
        Some("http://game.test.evil.test"),
        Some("https://game.test"),
    ] {
        let refused = server.connect_as(origin).await;
        assert!(
            refused.err().expect("refused").contains("403"),
            "origin {origin:?}"
        );
    }
    assert!(server.connect_as(Some("HTTP://GAME.TEST")).await.is_ok());
    server.stop().await;
}

#[tokio::test]
async fn a_socket_that_sends_too_fast_is_told_and_then_closed_while_others_go_on() {
    let server = Server::with(|config| config.rate = 5).await;
    let (mut quiet, _, mut friend, _, _) = two_players(&server, "snake").await;
    let mut flooder = server.connect().await;
    flooder.join("snake", json!({})).await;
    for number in 0..60 {
        flooder.send(json!({"t": "send", "data": number})).await;
    }
    assert_eq!(
        flooder.next_of("error").await["type"],
        "rate",
        "told once, still connected"
    );
    for number in 0..400 {
        if !flooder.try_send(json!({"t": "send", "data": number})).await {
            break;
        }
    }
    assert!(flooder.closed().await);
    let turned_away = server.connect_as(Some(ORIGIN)).await;
    assert!(
        turned_away.err().expect("refused").contains("429"),
        "an address that was closed for sending too much is turned away for a while"
    );
    quiet.send(json!({"t": "send", "data": "still fine"})).await;
    assert_eq!(friend.next_of("msg").await["data"], "still fine");
    server.stop().await;
}

#[tokio::test]
async fn a_message_over_the_limit_closes_the_socket() {
    let server = Server::with(|config| config.max_message = 1024).await;
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    first
        .send_text(&json!({"t": "send", "data": "x".repeat(2000)}).to_string())
        .await;
    assert!(first.closed().await);
    let mut other = server.connect().await;
    other.join("snake", json!({})).await;
    second.send(json!({"t": "send", "data": 1})).await;
    assert_eq!(second.next_of("msg").await["data"], 1);
    server.stop().await;
}

#[tokio::test]
async fn the_first_message_is_limited_further_than_the_rest() {
    let server = Server::start().await;
    let mut client = server.connect().await;
    client
        .send_text(&json!({"t": "join", "game": "snake", "name": "x".repeat(3000)}).to_string())
        .await;
    assert_eq!(client.next().await["type"], "too_big");
    assert!(client.closed().await);
    server.stop().await;
}

#[tokio::test]
async fn silence_before_the_first_message_is_cut_off() {
    let server = Server::with(|config| config.join_timeout = Duration::from_millis(300)).await;
    let mut client = server.connect().await;
    assert_eq!(client.next().await["type"], "too_slow");
    assert!(client.closed().await);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frame_that_claims_to_be_enormous_is_refused_before_it_is_read() {
    let server = Server::start().await;
    let mut stream = TcpStream::connect(server.addr()).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let handshake = format!(
        "GET /v1/ws HTTP/1.1\r\nHost: {}\r\nOrigin: {ORIGIN}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        server.addr()
    );
    stream.write_all(handshake.as_bytes()).unwrap();
    let mut buffer = [0_u8; 512];
    let read = stream.read(&mut buffer).unwrap();
    assert!(String::from_utf8_lossy(&buffer[..read]).starts_with("HTTP/1.1 101"));
    let mut frame = vec![0x81, 0xFF];
    frame.extend_from_slice(&(1_u64 << 62).to_be_bytes());
    frame.extend_from_slice(&[0, 0, 0, 0]);
    stream.write_all(&frame).unwrap();
    let started = Instant::now();
    let mut closed = false;
    loop {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => {
                closed = true;
                break;
            }
            Ok(_) if started.elapsed() > Duration::from_secs(5) => break,
            Ok(_) => {}
        }
    }
    assert!(closed, "the server closed the connection");
    assert_eq!(get(&server, "/healthz").await.status, 200);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_that_is_not_utf8_closes_the_socket() {
    let server = Server::start().await;
    let mut stream = TcpStream::connect(server.addr()).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let handshake = format!(
        "GET /v1/ws HTTP/1.1\r\nHost: {}\r\nOrigin: {ORIGIN}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        server.addr()
    );
    stream.write_all(handshake.as_bytes()).unwrap();
    let mut buffer = [0_u8; 512];
    _ = stream.read(&mut buffer).unwrap();
    let mask = [1_u8, 2, 3, 4];
    let payload = [0xff_u8, 0xfe, 0xfd];
    let mut frame = vec![0x81, 0x80 | 3];
    frame.extend_from_slice(&mask);
    frame.extend(
        payload
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ mask[index % 4]),
    );
    stream.write_all(&frame).unwrap();
    let mut closed = false;
    for _ in 0..10 {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => {
                closed = true;
                break;
            }
            Ok(_) => {}
        }
    }
    assert!(closed);
    server.stop().await;
}

#[tokio::test]
async fn a_player_who_never_reads_is_dropped_and_the_room_goes_on() {
    let server = Server::with(|config| {
        config.outbox = 16;
        config.rate = 10_000;
        config.bytes_per_second = 1 << 30;
        config.room_rate = 100_000;
        config.max_message = 16 * 1024;
    })
    .await;
    let (mut sender, _, mut reader, _, code) = two_players(&server, "snake").await;
    let mut sleeper = server.connect().await;
    sleeper.join("snake", json!({"code": code})).await;
    sender.next_of("join").await;
    reader.next_of("join").await;
    let big = "x".repeat(15_000);
    let mut away = false;
    for number in 0..3000 {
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
            let status = crate::common::admin(
                &server,
                "GET",
                "/admin/api/status",
                Some(server.running.admin_key()),
            )
            .await
            .json();
            if status["rooms"][0]["here"] == 2 {
                away = true;
                break;
            }
        }
    }
    assert!(away, "the room noticed that one player did not read");
    sender.send(json!({"t": "send", "data": "after"})).await;
    crate::common::within("the awaited state", async {
        loop {
            if reader.next_of("msg").await["data"] == "after" {
                break;
            }
        }
    })
    .await;
    server.stop().await;
}

#[tokio::test]
async fn one_address_cannot_hold_more_connections_than_allowed() {
    let server = Server::with(|config| config.per_address = 3).await;
    let mut held = Vec::new();
    for _ in 0..3 {
        held.push(server.connect().await);
    }
    let answer = http_async(
        server.addr(),
        "GET",
        "/healthz".into(),
        vec![],
        String::new(),
    )
    .await;
    assert_eq!(answer.status, 429);
    assert!(answer.headers.contains_key("retry-after"));
    drop(held);
    crate::common::within("the awaited state", async {
        loop {
            if get(&server, "/healthz").await.status == 200 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    server.stop().await;
}

#[tokio::test]
async fn guessing_codes_gets_an_address_blocked_for_a_while() {
    let server = Server::with(|config| config.failures_per_minute = 3).await;
    for _ in 0..3 {
        let mut guesser = server.connect().await;
        assert_eq!(
            guesser.join("snake", json!({"code": "BCDF"})).await["type"],
            "no_room"
        );
    }
    let refused = server.connect_as(Some(ORIGIN)).await;
    assert!(
        refused.err().expect("refused").contains("429"),
        "a blocked address is turned away before it speaks"
    );
    server.stop().await;
}

#[tokio::test]
async fn joins_from_one_address_are_limited_per_minute() {
    let server = Server::with(|config| config.joins_per_minute = 3).await;
    let mut kept = Vec::new();
    for _ in 0..3 {
        let mut client = server.connect().await;
        assert_eq!(client.join("snake", json!({})).await["t"], "joined");
        kept.push(client);
    }
    let mut fourth = server.connect().await;
    assert_eq!(fourth.join("snake", json!({})).await["type"], "too_fast");
    server.stop().await;
}

#[tokio::test]
async fn a_proxy_header_is_only_trusted_when_the_owner_says_so() {
    let server = Server::with(|config| config.joins_per_minute = 1).await;
    let mut first = server.connect().await;
    assert_eq!(first.join("snake", json!({})).await["t"], "joined");
    let mut second = server.connect().await;
    assert_eq!(second.join("snake", json!({})).await["type"], "too_fast");
    server.stop().await;

    let server = Server::with(|config| {
        config.joins_per_minute = 1;
        config.trust_proxy = vec![lobbybox::Network::parse("127.0.0.1").unwrap()];
    })
    .await;
    let connect_from = |address: &'static str| {
        let addr = server.addr();
        async move {
            use tokio_tungstenite::tungstenite::client::IntoClientRequest;
            let mut request = format!("ws://{addr}/v1/ws").into_client_request().unwrap();
            request
                .headers_mut()
                .insert("origin", ORIGIN.parse().unwrap());
            request
                .headers_mut()
                .insert("x-forwarded-for", address.parse().unwrap());
            let (socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
            crate::common::Client { socket }
        }
    };
    let mut one = connect_from("203.0.113.1").await;
    assert_eq!(one.join("snake", json!({})).await["t"], "joined");
    let mut two = connect_from("203.0.113.2").await;
    assert_eq!(two.join("snake", json!({})).await["t"], "joined");
    let mut three = connect_from("1.1.1.1, 203.0.113.1").await;
    assert_eq!(
        three.join("snake", json!({})).await["type"],
        "too_fast",
        "the last entry is the one the proxy saw"
    );
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_requests_do_not_hold_a_place_forever() {
    let server = Server::start().await;
    let mut stream = TcpStream::connect(server.addr()).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: x\r\nX-Slow: ")
        .unwrap();
    let started = Instant::now();
    let mut buffer = [0_u8; 256];
    let result = stream.read(&mut buffer);
    assert!(matches!(result, Ok(_) | Err(_)));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the server hung up on a request that never ended"
    );
    assert_eq!(get(&server, "/healthz").await.status, 200);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thousand_unfinished_requests_leave_room_for_a_real_player() {
    let server = Server::with(|config| {
        config.per_address = 5000;
        config.max_connections = 2000;
    })
    .await;
    let mut idle = Vec::new();
    for number in 0..1000 {
        if number % 25 == 24 {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let mut stream = connect_with_patience(server.addr());
        stream
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: x\r\nX-Slow: ")
            .unwrap();
        idle.push(stream);
    }
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    first.send(json!({"t": "send", "data": "real"})).await;
    assert_eq!(second.next_of("msg").await["data"], "real");
    assert_eq!(post_ok(&server).await, 201);
    drop(idle);
    server.stop().await;
}

async fn post_ok(server: &Server) -> u16 {
    crate::common::post_score(server, "snake", "Calm Fox", json!(5))
        .await
        .status
}

#[tokio::test]
async fn the_server_stops_taking_connections_at_its_limit() {
    let server = Server::with(|config| config.max_connections = 2).await;
    let mut held = Vec::new();
    for _ in 0..2 {
        held.push(server.connect().await);
    }
    let answer = http_async(
        server.addr(),
        "GET",
        "/healthz".into(),
        vec![],
        String::new(),
    )
    .await;
    assert_eq!(answer.status, 429);
    server.stop().await;
}

fn connect_with_patience(address: std::net::SocketAddr) -> TcpStream {
    for _ in 0..200 {
        if let Ok(stream) = TcpStream::connect(address) {
            return stream;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("the listen queue of the machine stayed full");
}

#[tokio::test]
async fn a_socket_that_sends_too_many_bytes_is_told_even_when_the_messages_are_few() {
    let server = Server::with(|config| {
        config.rate = 1000;
        config.bytes_per_second = 1000;
        config.max_message = 1024;
    })
    .await;
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    for number in 0..10 {
        first
            .send(json!({"t": "send", "data": {"n": number, "pad": "x".repeat(800)}}))
            .await;
    }
    assert_eq!(first.next_of("error").await["type"], "rate");
    assert_eq!(second.next_of("msg").await["data"]["n"], 0);
    server.stop().await;
}
