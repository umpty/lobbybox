use std::time::Duration;

use serde_json::json;

use crate::common::{Server, get, two_players};

#[tokio::test]
async fn a_second_player_joins_by_code_and_messages_reach_both() {
    let server = Server::start().await;
    let (mut first, one, mut second, two, code) = two_players(&server, "snake").await;
    assert_eq!(code.len(), 4);
    assert_eq!(one["t"], "joined");
    assert_eq!(two["players"].as_array().unwrap().len(), 2);
    assert_eq!(two["host"], one["you"]);
    assert_ne!(one["secret"], two["secret"]);
    assert!(one["secret"].as_str().unwrap().len() >= 32);
    first
        .send(json!({"t": "send", "data": {"x": 4, "y": 7}}))
        .await;
    for client in [&mut first, &mut second] {
        let message = client.next_of("msg").await;
        assert_eq!(message["data"], json!({"x": 4, "y": 7}));
        assert_eq!(message["from"], one["you"]);
        assert_eq!(message["to"], "all");
    }
    server.stop().await;
}

#[tokio::test]
async fn messages_carry_one_order_for_everybody() {
    let server = Server::start().await;
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    for number in 0..10 {
        let sender = if number % 2 == 0 {
            &mut first
        } else {
            &mut second
        };
        sender.send(json!({"t": "send", "data": number})).await;
    }
    let mut seen = [Vec::new(), Vec::new()];
    for (index, client) in [&mut first, &mut second].into_iter().enumerate() {
        for _ in 0..10 {
            let message = client.next_of("msg").await;
            seen[index].push((
                message["seq"].as_u64().unwrap(),
                message["data"].as_i64().unwrap(),
            ));
        }
    }
    assert_eq!(seen[0], seen[1]);
    assert!(seen[0].windows(2).all(|pair| pair[0].0 + 1 == pair[1].0));
    server.stop().await;
}

#[tokio::test]
async fn a_message_to_the_host_or_one_player_reaches_only_them() {
    let server = Server::start().await;
    let (mut host, one, mut guest, two, code) = two_players(&server, "snake").await;
    let mut third = server.connect().await;
    third.join("snake", json!({"code": code})).await;
    host.next_of("join").await;
    guest.next_of("join").await;
    third
        .send(json!({"t": "send", "to": "host", "data": "to host"}))
        .await;
    assert_eq!(host.next_of("msg").await["data"], "to host");
    guest
        .send(json!({"t": "send", "to": one["you"], "data": "to one"}))
        .await;
    assert_eq!(host.next_of("msg").await["data"], "to one");
    host.send(json!({"t": "send", "to": two["you"], "data": "to two"}))
        .await;
    let delivered = guest.next_of("msg").await;
    assert_eq!(delivered["data"], "to two");
    assert_eq!(delivered["to"], two["you"].to_string());
    host.send(json!({"t": "send", "to": 99, "data": 1})).await;
    assert_eq!(host.next_of("error").await["type"], "no_player");
    host.send(json!({"t": "send", "data": "end"})).await;
    assert_eq!(
        third.next_of("msg").await["data"],
        "end",
        "nothing else was waiting for the third player"
    );
    server.stop().await;
}

#[tokio::test]
async fn the_host_role_passes_on_when_the_host_leaves() {
    let server = Server::start().await;
    let (mut host, one, mut guest, two, _) = two_players(&server, "snake").await;
    host.send(json!({"t": "leave"})).await;
    let left = guest.next_of("left").await;
    assert_eq!(left["id"], one["you"]);
    let passed = guest.next_of("host").await;
    assert_eq!(passed["id"], two["you"]);
    assert!(host.closed().await);
    server.stop().await;
}

#[tokio::test]
async fn a_player_comes_back_with_the_secret_and_keeps_the_place() {
    let server = Server::start().await;
    let (first, one, mut second, two, code) = two_players(&server, "snake").await;
    first.drop_connection();
    assert_eq!(second.next_of("away").await["id"], one["you"]);
    assert_eq!(
        second.next_of("host").await["id"],
        two["you"],
        "the host role does not wait for a host who is gone"
    );
    let mut again = server.connect().await;
    again
        .send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    let joined = again.next().await;
    assert_eq!(joined["t"], "joined");
    assert_eq!(joined["back"], true);
    assert_eq!(joined["you"], one["you"]);
    assert_eq!(joined["name"], one["name"]);
    assert_eq!(
        joined["host"], one["you"],
        "the host who came back is host again"
    );
    assert_eq!(second.next_of("back").await["id"], one["you"]);
    again.send(json!({"t": "send", "data": 1})).await;
    assert_eq!(second.next_of("msg").await["from"], one["you"]);
    server.stop().await;
}

#[tokio::test]
async fn coming_back_needs_the_secret_and_the_name_is_not_enough() {
    let server = Server::start().await;
    let (first, one, _second, _, code) = two_players(&server, "snake").await;
    first.drop_connection();
    for (case, guess) in ["", "wrong", one["name"].as_str().unwrap(), &"0".repeat(48)]
        .into_iter()
        .enumerate()
    {
        let mut thief = server.connect().await;
        thief
            .send(json!({"t": "back", "game": "snake", "code": code, "secret": guess}))
            .await;
        assert_eq!(thief.next().await["type"], "no_room", "guess number {case}");
        assert!(thief.closed().await);
    }
    let mut again = server.connect().await;
    again
        .send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    assert_eq!(again.next().await["you"], one["you"]);
    server.stop().await;
}

#[tokio::test]
async fn the_secret_of_one_room_does_not_open_another_and_does_not_work_in_another_game() {
    let server = Server::start().await;
    let (_a, one, _b, _, code) = two_players(&server, "snake").await;
    let (_c, _, _d, _, other_code) = two_players(&server, "snake").await;
    let mut client = server.connect().await;
    client
        .send(json!({"t": "back", "game": "snake", "code": other_code, "secret": one["secret"]}))
        .await;
    assert_eq!(client.next().await["type"], "no_room");
    let mut client = server.connect().await;
    client
        .send(json!({"t": "back", "game": "pong", "code": code, "secret": one["secret"]}))
        .await;
    assert_eq!(client.next().await["type"], "no_room");
    server.stop().await;
}

#[tokio::test]
async fn a_second_connection_with_the_secret_replaces_the_first() {
    let server = Server::start().await;
    let (mut first, one, mut second, _, code) = two_players(&server, "snake").await;
    let mut replacement = server.connect().await;
    replacement
        .send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    assert_eq!(replacement.next().await["back"], true);
    assert!(first.closed().await);
    replacement.send(json!({"t": "send", "data": "hi"})).await;
    assert_eq!(second.next_of("msg").await["data"], "hi");
    server.stop().await;
}

#[tokio::test]
async fn a_place_is_kept_for_the_hold_time_and_then_given_up() {
    let server = Server::with(|config| config.hold = Duration::from_secs(1)).await;
    let (first, one, mut second, _, code) = two_players(&server, "snake").await;
    first.drop_connection();
    assert_eq!(second.next_of("away").await["id"], one["you"]);
    assert_eq!(second.next_of("left").await["id"], one["you"]);
    let mut late = server.connect().await;
    late.send(json!({"t": "back", "game": "snake", "code": code, "secret": one["secret"]}))
        .await;
    assert_eq!(late.next().await["type"], "no_room");
    server.stop().await;
}

#[tokio::test]
async fn an_empty_room_leaves_nothing_behind() {
    let server = Server::start().await;
    let mut client = server.connect().await;
    let joined = client.join("snake", json!({"public": true})).await;
    let code = joined["code"].as_str().unwrap().to_string();
    assert_eq!(
        get(&server, "/v1/games/snake/rooms").await.json()["rooms"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    client.send(json!({"t": "leave"})).await;
    assert!(client.closed().await);
    let mut seeker = server.connect().await;
    seeker
        .send(json!({"t": "join", "game": "snake", "code": code}))
        .await;
    assert_eq!(seeker.next().await["type"], "no_room");
    assert_eq!(
        get(&server, "/v1/games/snake/rooms").await.json()["rooms"],
        json!([])
    );
    server.stop().await;
}

#[tokio::test]
async fn a_room_where_everybody_vanished_is_removed_after_the_sleep() {
    let server = Server::with(|config| {
        config.hold = Duration::from_secs(1);
        config.sleep = Duration::from_secs(1);
    })
    .await;
    let mut client = server.connect().await;
    let joined = client.join("snake", json!({"public": true})).await;
    client.drop_connection();
    let code = joined["code"].as_str().unwrap().to_string();
    let key = server.running.admin_key().to_string();
    crate::common::within("the empty room being removed", async {
        while crate::common::admin(&server, "GET", "/admin/api/status", Some(&key))
            .await
            .json()["rooms_open"]
            != 0
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    assert_eq!(
        get(&server, "/v1/games/snake/rooms").await.json()["rooms"],
        json!([])
    );
    let mut seeker = server.connect().await;
    seeker
        .send(json!({"t": "join", "game": "snake", "code": code}))
        .await;
    assert_eq!(seeker.next().await["type"], "no_room");
    server.stop().await;
}

#[tokio::test]
async fn public_rooms_are_listed_until_they_are_full_and_private_ones_never() {
    let server = Server::with(|config| {
        config.games.insert(
            "tiny".into(),
            lobbybox::Rules {
                max_players: 2,
                ..lobbybox::Rules::default()
            },
        );
    })
    .await;
    let mut hidden = server.connect().await;
    hidden.join("tiny", json!({})).await;
    let mut open = server.connect().await;
    let joined = open.join("tiny", json!({"public": true})).await;
    let code = joined["code"].as_str().unwrap();
    let listed = get(&server, "/v1/games/tiny/rooms").await.json();
    assert_eq!(
        listed["rooms"],
        json!([{"code": code, "players": 1, "max": 2}])
    );
    assert_eq!(listed["next"], json!(null));
    let mut second = server.connect().await;
    assert_eq!(
        second.join("tiny", json!({"code": code})).await["t"],
        "joined"
    );
    let mut third = server.connect().await;
    assert_eq!(
        third.join("tiny", json!({"code": code})).await["type"],
        "room_full"
    );
    crate::common::within("the awaited state", async {
        loop {
            if get(&server, "/v1/games/tiny/rooms").await.json()["rooms"] == json!([]) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert_eq!(
        get(&server, "/v1/games/snake/rooms").await.json()["rooms"],
        json!([])
    );
    assert_eq!(get(&server, "/v1/games/nope/rooms").await.status, 404);
    server.stop().await;
}

#[tokio::test]
async fn the_list_of_public_rooms_is_paged() {
    let server = Server::start().await;
    let mut clients = Vec::new();
    for _ in 0..3 {
        let mut client = server.connect().await;
        client.join("snake", json!({"public": true})).await;
        clients.push(client);
    }
    let page = get(&server, "/v1/games/snake/rooms?limit=2").await.json();
    assert_eq!(page["rooms"].as_array().unwrap().len(), 2);
    let cursor = page["next"].as_str().unwrap();
    let rest = get(
        &server,
        &format!("/v1/games/snake/rooms?limit=2&cursor={cursor}"),
    )
    .await
    .json();
    assert_eq!(rest["rooms"].as_array().unwrap().len(), 1);
    assert_eq!(rest["next"], json!(null));
    assert_eq!(
        get(&server, "/v1/games/snake/rooms?limit=0").await.status,
        200,
        "a limit is clamped, not refused"
    );
    assert_eq!(
        get(&server, "/v1/games/snake/rooms?days=1").await.status,
        400
    );
    assert_eq!(
        get(&server, "/v1/games/snake/rooms?extra=1").await.status,
        400
    );
    server.stop().await;
}

#[tokio::test]
async fn names_come_from_a_list_unless_the_owner_allows_free_names() {
    let server = Server::start().await;
    let mut client = server.connect().await;
    let joined = client.join("snake", json!({"name": "Ann"})).await;
    let name = joined["name"].as_str().unwrap();
    assert_ne!(name, "Ann");
    assert_eq!(name.split(' ').count(), 2);
    let code = joined["code"].as_str().unwrap();
    let mut other = server.connect().await;
    let taken = other
        .join("snake", json!({"code": code, "name": name}))
        .await;
    assert_ne!(taken["name"].as_str().unwrap(), name);
    server.stop().await;

    let server = Server::with(|config| config.free_names = true).await;
    let mut client = server.connect().await;
    let joined = client.join("snake", json!({"name": "Ann"})).await;
    assert_eq!(joined["name"], "Ann");
    let code = joined["code"].as_str().unwrap();
    let mut same = server.connect().await;
    assert_eq!(
        same.join("snake", json!({"code": code, "name": "Ann"}))
            .await["type"],
        "name_taken"
    );
    for bad in [
        "http",
        "a.b",
        "<script>",
        "",
        "this name is far too long",
        "tab\there",
    ] {
        let mut other = server.connect().await;
        assert_eq!(
            other
                .join("snake", json!({"code": code, "name": bad}))
                .await["type"],
            "name_invalid",
            "{bad:?}"
        );
    }
    server.stop().await;
}

#[tokio::test]
async fn links_are_not_passed_on_unless_the_owner_allows_them() {
    let server = Server::start().await;
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    for data in [
        json!("see http://x.example"),
        json!({"a": ["www.x.example"]}),
        json!("h\u{200b}ttp:\u{200b}//x"),
    ] {
        first.send(json!({"t": "send", "data": data})).await;
        assert_eq!(first.next_of("error").await["type"], "link");
    }
    first.send(json!({"t": "send", "data": {"x": 1}})).await;
    assert_eq!(
        second.next_of("msg").await["data"],
        json!({"x": 1}),
        "no link message came before this one"
    );
    server.stop().await;

    let server = Server::with(|config| config.allow_links = true).await;
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    first
        .send(json!({"t": "send", "data": "http://ok.example"}))
        .await;
    assert_eq!(second.next_of("msg").await["data"], "http://ok.example");
    server.stop().await;
}

#[tokio::test]
async fn bad_messages_get_an_error_and_the_connection_stays() {
    let server = Server::start().await;
    let (mut first, _, mut second, _, _) = two_players(&server, "snake").await;
    for bad in [
        "nonsense",
        "[]",
        "{\"t\":\"send\"}",
        "{\"t\":\"join\",\"game\":\"snake\"}",
        "{\"t\":\"send\",\"data\":1,\"extra\":2}",
    ] {
        first.send_text(bad).await;
        assert_eq!(first.next_of("error").await["type"], "bad_message", "{bad}");
    }
    first.send(json!({"t": "send", "data": 1})).await;
    assert_eq!(second.next_of("msg").await["data"], 1);
    server.stop().await;
}

#[tokio::test]
async fn unknown_games_and_rooms_are_refused() {
    let server = Server::start().await;
    let mut client = server.connect().await;
    assert_eq!(client.join("nope", json!({})).await["type"], "no_game");
    let mut client = server.connect().await;
    assert_eq!(
        client.join("snake", json!({"code": "BCDF"})).await["type"],
        "no_room"
    );
    let mut client = server.connect().await;
    assert_eq!(
        client.join("snake", json!({"code": "abc"})).await["type"],
        "no_room"
    );
    let mut client = server.connect().await;
    client.send(json!({"t": "send", "data": 1})).await;
    assert_eq!(client.next().await["type"], "bad_message");
    server.stop().await;
}

#[tokio::test]
async fn a_full_room_refuses_and_the_room_cap_holds() {
    let server = Server::with(|config| config.max_rooms = 1).await;
    let mut first = server.connect().await;
    assert_eq!(first.join("snake", json!({})).await["t"], "joined");
    let mut second = server.connect().await;
    assert_eq!(second.join("snake", json!({})).await["type"], "busy");
    server.stop().await;
}

#[tokio::test]
async fn one_address_cannot_fill_the_table_of_rooms() {
    let server = Server::with(|config| {
        config.rooms_per_address = 2;
        config.hold = Duration::from_secs(1);
    })
    .await;
    let mut kept = Vec::new();
    for _ in 0..2 {
        let mut client = server.connect().await;
        assert_eq!(client.join("snake", json!({})).await["t"], "joined");
        kept.push(client);
    }
    let mut third = server.connect().await;
    assert_eq!(third.join("snake", json!({})).await["type"], "busy");
    let held = kept.remove(0);
    held.drop_connection();
    crate::common::within("the awaited state", async {
        loop {
            let mut again = server.connect().await;
            if again.join("snake", json!({})).await["t"] == "joined" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    server.stop().await;
}
