use std::collections::BTreeSet;

use serde_json::Value;

use crate::common::{Server, admin, get, http_async};

#[tokio::test]
async fn every_documented_route_exists_and_answers_in_the_documented_shape() {
    let server = Server::start().await;
    let key = server.running.admin_key().to_string();
    let spec: Value = serde_json::from_str(lobbybox::OPENAPI).unwrap();
    let mut seen = BTreeSet::new();
    for (path, methods) in spec["paths"].as_object().unwrap() {
        for (method, operation) in methods.as_object().unwrap() {
            let concrete = path.replace("{game}", "snake").replace("{id}", "999");
            let authorised = operation.get("security").is_some();
            let answer = if authorised {
                admin(
                    &server,
                    if method == "get" { "GET" } else { "DELETE" },
                    &concrete,
                    Some(&key),
                )
                .await
            } else if method == "get" {
                get(&server, &concrete).await
            } else {
                http_async(
                    server.addr(),
                    "POST",
                    concrete.clone(),
                    vec![],
                    String::new(),
                )
                .await
            };
            let documented = operation["responses"].as_object().unwrap();
            assert!(
                documented.contains_key(&answer.status.to_string()),
                "{method} {path} answered {} which the document does not list",
                answer.status
            );
            if answer.status >= 400 {
                assert_eq!(
                    answer.headers["content-type"], "application/problem+json",
                    "{method} {path}"
                );
                let problem = answer.json();
                for field in ["type", "title", "status", "code"] {
                    assert!(
                        problem.get(field).is_some(),
                        "{method} {path} lacks {field}"
                    );
                }
            }
            seen.insert(format!("{method} {path}"));
        }
    }
    assert!(seen.len() >= 14, "{seen:?}");
    server.stop().await;
}

#[test]
fn the_errors_in_the_document_of_errors_are_the_ones_the_program_sends() {
    let text =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/errors.md")).unwrap();
    let source = [
        include_str!("../../src/http.rs"),
        include_str!("../../src/socket.rs"),
        include_str!("../../src/room.rs"),
    ]
    .concat();
    for code in [
        "origin",
        "rate",
        "key",
        "score_low",
        "score_high",
        "score_rate",
        "score_repeat",
        "no_game",
        "no_room",
        "room_full",
        "name_invalid",
        "name_taken",
        "link",
        "too_big",
        "bad_message",
        "too_fast",
        "busy",
        "no_player",
        "not_found",
    ] {
        assert!(
            text.contains(&format!("`{code}`")),
            "{code} is not in docs/errors.md"
        );
        assert!(
            source.contains(&format!("\"{code}\"")),
            "{code} is no longer sent"
        );
    }
}
