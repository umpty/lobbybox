use std::time::Duration;

use serde_json::{Value, json};

use crate::common::{Client, Server, get, within};

const HOLD: Duration = Duration::from_secs(1);
const PAST_HOLD: Duration = Duration::from_millis(1600);

async fn server() -> Server {
    Server::with(|config| {
        config.hold = HOLD;
        config.sleep = Duration::from_secs(60);
        for (game, max_players) in [("duo", 2), ("trio", 3)] {
            config.games.insert(
                game.into(),
                lobbybox::Rules {
                    max_players,
                    ..lobbybox::Rules::default()
                },
            );
        }
    })
    .await
}

async fn enter(server: &Server, game: &str, extra: Value) -> (Client, Value) {
    let mut client = server.connect().await;
    let answer = client.join(game, extra).await;
    (client, answer)
}

async fn come_back(server: &Server, game: &str, code: &str, joined: &Value) -> (Client, Value) {
    let mut client = server.connect().await;
    client
        .send(json!({"t": "back", "game": game, "code": code, "secret": joined["secret"]}))
        .await;
    let answer = client.next().await;
    (client, answer)
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(150)).await;
}

#[tokio::test]
async fn a_friend_who_closes_the_window_and_opens_the_link_elsewhere_gets_in() {
    let server = server().await;
    let (maker, one) = enter(&server, "duo", json!({})).await;
    let code = one["code"].as_str().unwrap().to_string();
    maker.drop_connection();
    settle().await;
    let (friend, two) = enter(&server, "duo", json!({"code": code})).await;
    assert_eq!(two["t"], "joined");
    friend.drop_connection();
    tokio::time::sleep(PAST_HOLD).await;
    let (_again, answer) = enter(&server, "duo", json!({"code": code})).await;
    assert_eq!(answer["t"], "joined", "{answer}");
    let (_maker, back) = come_back(&server, "duo", &code, &one).await;
    assert_eq!(back["you"], one["you"], "the maker still has the place");
    assert_eq!(back["host"], one["you"]);
    server.stop().await;
}

#[tokio::test]
async fn a_friend_gets_in_after_the_line_of_the_maker_dropped_for_a_moment() {
    let server = server().await;
    let (maker, one) = enter(&server, "duo", json!({})).await;
    let code = one["code"].as_str().unwrap().to_string();
    let (friend, two) = enter(&server, "duo", json!({"code": code})).await;
    friend.drop_connection();
    settle().await;
    maker.drop_connection();
    settle().await;
    let (mut maker, back) = come_back(&server, "duo", &code, &one).await;
    assert_eq!(back["t"], "joined");
    let left = maker.next_of("left").await;
    assert_eq!(
        left["id"], two["you"],
        "the place of the friend ends as it always does"
    );
    let (_again, answer) = enter(&server, "duo", json!({"code": code})).await;
    assert_eq!(answer["t"], "joined", "{answer}");
    server.stop().await;
}

#[tokio::test]
async fn a_place_is_safe_for_the_hold_also_in_a_full_room() {
    let server = server().await;
    let (_maker, one) = enter(&server, "duo", json!({})).await;
    let code = one["code"].as_str().unwrap().to_string();
    let (friend, two) = enter(&server, "duo", json!({"code": code})).await;
    friend.drop_connection();
    settle().await;
    let (_other, answer) = enter(&server, "duo", json!({"code": code})).await;
    assert_eq!(answer["type"], "room_full");
    let (_friend, back) = come_back(&server, "duo", &code, &two).await;
    assert_eq!(back["you"], two["you"]);
    server.stop().await;
}

#[tokio::test]
async fn the_place_of_the_maker_is_never_given_away() {
    let server = server().await;
    let (maker, one) = enter(&server, "duo", json!({})).await;
    let code = one["code"].as_str().unwrap().to_string();
    maker.drop_connection();
    settle().await;
    let (_friend, two) = enter(&server, "duo", json!({"code": code})).await;
    assert_eq!(two["t"], "joined");
    tokio::time::sleep(PAST_HOLD).await;
    let (_third, answer) = enter(&server, "duo", json!({"code": code})).await;
    assert_eq!(answer["type"], "room_full");
    let (_maker, back) = come_back(&server, "duo", &code, &one).await;
    assert_eq!(back["you"], one["you"]);
    server.stop().await;
}

#[tokio::test]
async fn places_in_a_room_that_slept_are_kept_as_long_as_nobody_else_needs_them() {
    let server = server().await;
    let (maker, one) = enter(&server, "trio", json!({})).await;
    let code = one["code"].as_str().unwrap().to_string();
    let (friend, two) = enter(&server, "trio", json!({"code": code})).await;
    friend.drop_connection();
    maker.drop_connection();
    tokio::time::sleep(PAST_HOLD).await;
    let (_maker, back) = come_back(&server, "trio", &code, &one).await;
    assert_eq!(back["t"], "joined");
    tokio::time::sleep(PAST_HOLD).await;
    let (_friend, again) = come_back(&server, "trio", &code, &two).await;
    assert_eq!(again["you"], two["you"], "{again}");
    server.stop().await;
}

#[tokio::test]
async fn the_place_that_has_been_empty_longest_is_given_first() {
    let server = server().await;
    let (_maker, one) = enter(&server, "trio", json!({})).await;
    let code = one["code"].as_str().unwrap().to_string();
    let (second, two) = enter(&server, "trio", json!({"code": code})).await;
    let (third, three) = enter(&server, "trio", json!({"code": code})).await;
    second.drop_connection();
    tokio::time::sleep(Duration::from_millis(300)).await;
    third.drop_connection();
    let (_quick, answer) = enter(&server, "trio", json!({"code": code})).await;
    assert_eq!(answer["type"], "room_full");
    server.stop().await;

    let server = Server::with(|config| {
        config.hold = HOLD;
        config.sleep = Duration::from_secs(60);
        config.games.insert(
            "trio".into(),
            lobbybox::Rules {
                max_players: 3,
                ..lobbybox::Rules::default()
            },
        );
    })
    .await;
    let (maker, one) = enter(&server, "trio", json!({})).await;
    let code = one["code"].as_str().unwrap().to_string();
    let (second, two_again) = enter(&server, "trio", json!({"code": code})).await;
    let (third, three_again) = enter(&server, "trio", json!({"code": code})).await;
    second.drop_connection();
    tokio::time::sleep(Duration::from_millis(300)).await;
    third.drop_connection();
    maker.drop_connection();
    tokio::time::sleep(PAST_HOLD).await;
    let (_new, answer) = enter(&server, "trio", json!({"code": code})).await;
    assert_eq!(answer["t"], "joined", "{answer}");
    let (_third, back) = come_back(&server, "trio", &code, &three_again).await;
    assert_eq!(back["t"], "joined", "the one who left last keeps the place");
    let (_second, gone) = come_back(&server, "trio", &code, &two_again).await;
    assert_eq!(gone["type"], "no_room");
    drop((two, three));
    server.stop().await;
}

#[tokio::test]
async fn the_maker_who_left_alone_keeps_the_place_although_the_friend_came_quickly() {
    let server = server().await;
    let (maker, one) = enter(&server, "duo", json!({})).await;
    let code = one["code"].as_str().unwrap().to_string();
    maker.drop_connection();
    settle().await;
    let (_friend, two) = enter(&server, "duo", json!({"code": code})).await;
    assert_eq!(two["t"], "joined");
    tokio::time::sleep(PAST_HOLD).await;
    let (_maker, back) = come_back(&server, "duo", &code, &one).await;
    assert_eq!(back["you"], one["you"], "{back}");
    server.stop().await;
}

#[tokio::test]
async fn a_public_room_with_a_place_to_give_is_listed_again() {
    let server = server().await;
    let (maker, one) = enter(&server, "duo", json!({"public": true})).await;
    let code = one["code"].as_str().unwrap().to_string();
    let (friend, _) = enter(&server, "duo", json!({"code": code})).await;
    assert_eq!(
        get(&server, "/v1/games/duo/rooms").await.json()["rooms"],
        json!([])
    );
    friend.drop_connection();
    maker.drop_connection();
    tokio::time::sleep(PAST_HOLD).await;
    let (_maker, back) = come_back(&server, "duo", &code, &one).await;
    assert_eq!(back["t"], "joined");
    within("the room with an empty place being listed", async {
        while get(&server, "/v1/games/duo/rooms").await.json()["rooms"]
            != json!([{"code": code, "players": 1, "max": 2}])
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    server.stop().await;
}

#[tokio::test]
async fn a_newcomer_after_a_short_gap_sees_an_abandoned_place_end_as_it_always_does() {
    let server = server().await;
    let (maker, one) = enter(&server, "trio", json!({})).await;
    let code = one["code"].as_str().unwrap().to_string();
    let (friend, two) = enter(&server, "trio", json!({"code": code})).await;
    friend.drop_connection();
    settle().await;
    maker.drop_connection();
    settle().await;
    let (mut newcomer, answer) = enter(&server, "trio", json!({"code": code})).await;
    assert_eq!(answer["t"], "joined");
    let left = newcomer.next_of("left").await;
    assert_eq!(left["id"], two["you"]);
    server.stop().await;
}
