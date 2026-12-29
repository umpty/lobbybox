use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use serde_json::json;

use crate::common::{ORIGIN, http, temp_dir};

pub(crate) fn start(data: &std::path::Path) -> (Child, std::net::SocketAddr) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lobbybox"))
        .args([
            "serve",
            "--game",
            "snake",
            "--origin",
            ORIGIN,
            "--listen",
            "127.0.0.1:0",
            "--data",
        ])
        .arg(data)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the program starts");
    let mut lines = BufReader::new(child.stderr.take().expect("stderr"));
    let mut line = String::new();
    lines.read_line(&mut line).expect("a first line");
    let address = line
        .split_whitespace()
        .find_map(|word| word.strip_prefix("listen="))
        .unwrap_or_else(|| panic!("no address in {line:?}"))
        .parse()
        .expect("address");
    assert!(line.contains("admin_key_file="));
    let key = std::fs::read_to_string(data.join("admin.key")).expect("key file");
    assert!(
        !line.contains(key.trim()),
        "the key is in the file, never in the log"
    );
    (child, address)
}

#[test]
fn a_score_survives_a_kill_right_after_the_answer() {
    let data = temp_dir("kill");
    let (mut child, address) = start(&data);
    let mut last = 0;
    for value in 1..=20 {
        let answer = http(
            address,
            "POST",
            "/v1/games/snake/scores",
            &[("Origin", ORIGIN), ("Content-Type", "application/json")],
            &json!({"name": "Calm Fox", "value": value}).to_string(),
        );
        if answer.status == 201 {
            last = value;
        } else {
            assert_eq!(answer.status, 429, "only the rate of the game stops it");
            break;
        }
    }
    assert!(last >= 3);
    child.kill().expect("kill with signal 9");
    child.wait().expect("reaped");
    let (mut again, address) = start(&data);
    let top = http(
        address,
        "GET",
        "/v1/games/snake/top",
        &[("Origin", ORIGIN)],
        "",
    )
    .json();
    assert_eq!(
        top["scores"][0]["value"], last,
        "every score that was answered with 201 is there"
    );
    again.kill().expect("kill");
    again.wait().expect("reaped");
    _ = std::fs::remove_dir_all(&data);
}

#[test]
fn the_program_stops_cleanly_on_a_term_signal() {
    let data = temp_dir("term");
    let (mut child, address) = start(&data);
    assert_eq!(http(address, "GET", "/healthz", &[], "").status, 200);
    let status = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("kill command");
    assert!(status.success());
    let exit = child.wait().expect("exit");
    assert!(exit.success(), "{exit:?}");
    _ = std::fs::remove_dir_all(&data);
}
