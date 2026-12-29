use std::ffi::OsString;
use std::fs;

use lobbybox::run;

use crate::common::temp_dir;

fn call(arguments: &[&str]) -> (u8, String, String) {
    let arguments: Vec<OsString> = std::iter::once("lobbybox")
        .chain(arguments.iter().copied())
        .map(OsString::from)
        .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(&arguments, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[test]
fn help_and_version_work_and_exit_zero() {
    let (code, out, err) = call(&["--help"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(
        out.contains("serve")
            && out.contains("backup")
            && out.contains("restore")
            && out.contains("Exit codes")
    );
    let (code, out, _) = call(&["serve", "--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("--game") && out.contains("--origin") && out.contains("--free-names"));
    let (code, out, _) = call(&["--version"]);
    assert_eq!(
        (code, out),
        (0, format!("lobbybox {}\n", env!("CARGO_PKG_VERSION")))
    );
}

#[test]
fn wrong_usage_exits_two_and_names_the_mistake() {
    for arguments in [
        &[][..],
        &["nope"],
        &["serve"],
        &["serve", "--game", "snake"],
        &["serve", "--origin", "https://a.example"],
        &[
            "serve", "--game", "s", "--origin", "x", "--listen", "nonsense",
        ],
        &["backup"],
        &["restore"],
        &["serve", "--gme", "x"],
    ] {
        let (code, out, err) = call(arguments);
        assert_eq!((code, out.as_str()), (2, ""), "{arguments:?}");
        assert!(
            err.contains("Usage") || err.starts_with("error:"),
            "{arguments:?}: {err}"
        );
    }
}

#[test]
fn a_bad_configuration_is_refused_before_anything_starts() {
    let dir = temp_dir("cli-config");
    let data = dir.to_str().unwrap();
    fs::create_dir_all(&dir).unwrap();
    let other = dir.join("rules.toml");
    fs::write(&other, "[other]\nmax = 5\n").unwrap();
    let bad = dir.join("bad.toml");
    fs::write(&bad, "[snake]\nmin = 9\nmax = 1\n").unwrap();
    let (other, bad) = (other.to_str().unwrap(), bad.to_str().unwrap());
    let cases: [(&[&str], &str); 8] = [
        (
            &["--game", "Snake", "--origin", "https://a.example"],
            "not a game name",
        ),
        (&["--game", "snake", "--origin", "*"], "not an origin"),
        (
            &["--game", "snake", "--origin", "https://a.example/path"],
            "not an origin",
        ),
        (
            &[
                "--game",
                "snake",
                "--origin",
                "https://a.example",
                "--rules",
                other,
            ],
            "not a --game",
        ),
        (
            &[
                "--game",
                "snake",
                "--origin",
                "https://a.example",
                "--rules",
                bad,
            ],
            "min is above max",
        ),
        (
            &[
                "--game",
                "snake",
                "--origin",
                "https://a.example",
                "--rules",
                "/nonexistent/rules.toml",
            ],
            "rules.toml",
        ),
        (
            &[
                "--game",
                "snake",
                "--origin",
                "https://a.example",
                "--rate",
                "0",
            ],
            "rate",
        ),
        (
            &[
                "--game",
                "snake",
                "--origin",
                "https://a.example",
                "--hold",
                "0",
            ],
            "hold",
        ),
    ];
    for (extra, message) in cases {
        let mut arguments = vec!["serve", "--data", data];
        arguments.extend(extra);
        let (code, out, err) = call(&arguments);
        assert_eq!((code, out.as_str()), (1, ""), "{arguments:?}");
        assert!(err.contains(message), "{arguments:?}: {err}");
        assert!(err.starts_with("lobbybox: "));
    }
    assert!(
        !dir.join("lobbybox.db").exists(),
        "a refused configuration creates no database"
    );
    _ = fs::remove_dir_all(&dir);
}

#[test]
fn completions_and_the_manual_come_from_the_same_definition() {
    let (code, out, _) = call(&["completions", "bash"]);
    assert_eq!(code, 0);
    assert!(out.contains("lobbybox") && out.contains("--origin"));
    let (code, out, _) = call(&["man"]);
    assert_eq!(code, 0);
    assert!(out.contains(".TH lobbybox") && out.contains("serve"));
    assert_eq!(call(&["completions", "nosuchshell"]).0, 2);
}

#[tokio::test]
async fn backup_and_restore_round_trip_through_the_command_line() {
    let server = crate::common::Server::start().await;
    crate::common::post_score(&server, "snake", "Calm Fox", serde_json::json!(5)).await;
    let data = server.dir.to_str().unwrap().to_string();
    let file = server.dir.join("copy.db");
    let target = file.to_str().unwrap().to_string();
    let (code, out, err) = call(&["backup", &target, "--data", &data]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert_eq!(out, format!("wrote 1 scores to {target}\n"));
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let (code, _, err) = call(&["backup", &target, "--data", &data]);
    assert_eq!(code, 1);
    assert!(err.contains("exists already"));
    crate::common::post_score(&server, "snake", "Brave Otter", serde_json::json!(6)).await;
    let (code, _, err) = call(&["restore", &target, "--data", &data]);
    assert_eq!(code, 1, "no terminal, no --yes");
    assert!(err.contains("--yes"), "{err}");
    let key = server.running.admin_key().to_string();
    assert_eq!(
        crate::common::admin(&server, "GET", "/admin/api/status", Some(&key))
            .await
            .json()["scores_stored"],
        2
    );
    let (code, out, err) = call(&["restore", &target, "--data", &data, "--yes"]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert!(out.contains("restored 1 scores") && out.contains("before-restore"));
    assert_eq!(
        crate::common::admin(&server, "GET", "/admin/api/status", Some(&key))
            .await
            .json()["scores_stored"],
        1
    );
    let junk = server.dir.join("junk.db");
    fs::write(&junk, "not a database").unwrap();
    let (code, _, err) = call(&["restore", junk.to_str().unwrap(), "--data", &data, "--yes"]);
    assert_eq!(code, 1);
    assert!(err.starts_with("lobbybox: "));
    assert_eq!(
        crate::common::admin(&server, "GET", "/admin/api/status", Some(&key))
            .await
            .json()["scores_stored"],
        1,
        "a refused restore changed nothing"
    );
    let (code, _, err) = call(&[
        "backup",
        server.dir.join("x.db").to_str().unwrap(),
        "--data",
        "/nonexistent/lobbybox",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("does not exist"));
    server.stop().await;
}

use std::os::unix::fs::PermissionsExt;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_asks_a_running_server_and_fails_when_there_is_none() {
    let server = crate::common::Server::start().await;
    let address = server.addr().to_string();
    let (code, out, err) = call(&["health", "--listen", &address]);
    assert_eq!((code, out.as_str(), err.as_str()), (0, "", ""));
    server.stop().await;
    let (code, _, err) = call(&["health", "--listen", &address]);
    assert_eq!(code, 1);
    assert!(err.starts_with("lobbybox: "));
}
