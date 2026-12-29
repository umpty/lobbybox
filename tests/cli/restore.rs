use std::ffi::OsString;
use std::fs;
use std::path::Path;

use lobbybox::run;
use rusqlite::Connection;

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

fn database(dir: &Path, rows: &[(&str, i64)]) {
    fs::create_dir_all(dir).unwrap();
    let conn = Connection::open(dir.join("lobbybox.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS scores (id INTEGER PRIMARY KEY, game TEXT NOT NULL, name TEXT NOT NULL, value INTEGER NOT NULL, at INTEGER NOT NULL) STRICT; PRAGMA user_version = 1; DELETE FROM scores;",
    )
    .unwrap();
    for (name, value) in rows {
        conn.execute(
            "INSERT INTO scores (game, name, value, at) VALUES ('snake', ?1, ?2, 100)",
            rusqlite::params![name, value],
        )
        .unwrap();
    }
}

fn contents(path: &Path) -> Vec<(String, i64)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT name, value FROM scores ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn kept(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut found: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("lobbybox.db.before-restore")
        })
        .collect();
    found.sort();
    found
}

#[test]
fn undoing_a_restore_brings_back_exactly_what_was_there() {
    let dir = temp_dir("circle");
    let data = dir.to_str().unwrap();
    database(&dir, &[("Kind Seal", 999)]);
    let backup = dir.join("b.db");
    let other = temp_dir("circle-other");
    database(&other, &[("Calm Fox", 111)]);
    fs::copy(other.join("lobbybox.db"), &backup).unwrap();
    let (code, out, err) = call(&["restore", backup.to_str().unwrap(), "--data", data, "--yes"]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert_eq!(
        contents(&dir.join("lobbybox.db")),
        [("Calm Fox".to_string(), 111)]
    );
    let first_kept = kept(&dir);
    assert_eq!(first_kept.len(), 1);
    let (code, out, err) = call(&[
        "restore",
        first_kept[0].to_str().unwrap(),
        "--data",
        data,
        "--yes",
    ]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert_eq!(
        contents(&dir.join("lobbybox.db")),
        [("Kind Seal".to_string(), 999)],
        "the circle is closed"
    );
    let now_kept = kept(&dir);
    assert_eq!(now_kept.len(), 2, "nothing that was kept is removed");
    assert_eq!(
        contents(&now_kept[0]).len() + contents(&now_kept[1]).len(),
        2
    );
    _ = fs::remove_dir_all(&dir);
    _ = fs::remove_dir_all(&other);
}

#[test]
fn restoring_the_same_file_twice_keeps_every_earlier_state() {
    let dir = temp_dir("twice");
    let data = dir.to_str().unwrap();
    database(&dir, &[("Zesty Fox", 5)]);
    let other = temp_dir("twice-other");
    database(&other, &[("Calm Fox", 111)]);
    let backup = other.join("lobbybox.db");
    for _ in 0..2 {
        let (code, _, err) = call(&["restore", backup.to_str().unwrap(), "--data", data, "--yes"]);
        assert_eq!((code, err.as_str()), (0, ""));
    }
    let states: Vec<_> = kept(&dir).iter().map(|path| contents(path)).collect();
    assert!(
        states.contains(&vec![("Zesty Fox".to_string(), 5)]),
        "the first state is still somewhere: {states:?}"
    );
    _ = fs::remove_dir_all(&dir);
    _ = fs::remove_dir_all(&other);
}

#[test]
fn a_damaged_database_is_put_aside_and_the_restore_goes_on() {
    let dir = temp_dir("damaged");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("lobbybox.db"),
        b"this is not a database, it is long enough to look like a file",
    )
    .unwrap();
    let other = temp_dir("damaged-other");
    database(&other, &[("Calm Fox", 111)]);
    let (code, out, err) = call(&[
        "restore",
        other.join("lobbybox.db").to_str().unwrap(),
        "--data",
        dir.to_str().unwrap(),
        "--yes",
    ]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert!(out.contains("damaged"), "it names what it put aside: {out}");
    assert_eq!(
        contents(&dir.join("lobbybox.db")),
        [("Calm Fox".to_string(), 111)]
    );
    let aside = fs::read_dir(&dir).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("damaged")
    });
    assert!(aside);
    _ = fs::remove_dir_all(&dir);
    _ = fs::remove_dir_all(&other);
}

#[test]
fn a_database_of_a_newer_version_is_not_restored() {
    let dir = temp_dir("newer");
    database(&dir, &[("Calm Fox", 1)]);
    let other = temp_dir("newer-other");
    database(&other, &[("Kind Seal", 2)]);
    Connection::open(other.join("lobbybox.db"))
        .unwrap()
        .execute_batch("PRAGMA user_version = 9")
        .unwrap();
    let (code, _, err) = call(&[
        "restore",
        other.join("lobbybox.db").to_str().unwrap(),
        "--data",
        dir.to_str().unwrap(),
        "--yes",
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("not a lobbybox database"), "{err}");
    assert_eq!(
        contents(&dir.join("lobbybox.db")),
        [("Calm Fox".to_string(), 1)]
    );
    _ = fs::remove_dir_all(&dir);
    _ = fs::remove_dir_all(&other);
}

#[test]
fn restore_compares_content_and_not_only_the_number_of_rows() {
    let dir = temp_dir("content");
    database(&dir, &[("Calm Fox", 1)]);
    let other = temp_dir("content-other");
    database(&other, &[("Kind Seal", 2)]);
    let (code, _, _) = call(&[
        "restore",
        other.join("lobbybox.db").to_str().unwrap(),
        "--data",
        dir.to_str().unwrap(),
        "--yes",
    ]);
    assert_eq!(code, 0);
    assert_eq!(
        contents(&dir.join("lobbybox.db")),
        [("Kind Seal".to_string(), 2)]
    );
    _ = fs::remove_dir_all(&dir);
    _ = fs::remove_dir_all(&other);
}
