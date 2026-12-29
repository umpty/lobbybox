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

fn codes_in(source: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for marker in ["problem(", "failure(", "Complain(", "refuse("] {
        for (start, _) in source.match_indices(marker) {
            if source[..start].ends_with("fn ") {
                continue;
            }
            let window: String = source[start + marker.len()..].chars().take(200).collect();
            let mut rest = window.as_str();
            while let Some(open) = rest.find('"') {
                let after = &rest[open + 1..];
                let Some(close) = after.find('"') else { break };
                let literal = &after[..close];
                if !literal.is_empty()
                    && literal
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
                {
                    found.insert(literal.to_string());
                    break;
                }
                rest = &after[close + 1..];
            }
        }
    }
    let mut rest = source;
    while let Some(open) = rest.find("(\"") {
        let after = &rest[open + 2..];
        if let Some(close) = after.find("\", \"") {
            let literal = &after[..close];
            if !literal.is_empty()
                && literal
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            {
                found.insert(literal.to_string());
            }
        }
        rest = after;
    }
    found
}

#[test]
fn the_errors_in_the_document_of_errors_are_the_ones_the_program_sends() {
    let text =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/errors.md")).unwrap();
    let documented: BTreeSet<String> = text
        .lines()
        .filter_map(|line| line.strip_prefix("| `"))
        .filter_map(|line| line.split('`').next())
        .map(str::to_string)
        .collect();
    let mut sent = codes_in(
        &[
            include_str!("../../src/http.rs"),
            include_str!("../../src/socket.rs"),
            include_str!("../../src/room.rs"),
        ]
        .concat(),
    );
    sent.remove("closed");
    sent.remove("slowed");
    for code in &sent {
        assert!(
            documented.contains(code),
            "{code} is sent and not in docs/errors.md"
        );
    }
    for code in &documented {
        assert!(
            sent.contains(code),
            "{code} is in docs/errors.md and is no longer sent"
        );
    }
    assert!(sent.len() >= 28, "the scan found {}", sent.len());
}
