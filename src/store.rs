use std::fs::{self, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread;

use rusqlite::{Connection, OpenFlags, OptionalExtension, backup, params};
use tokio::sync::oneshot;

use crate::rules::{Refusal, Rules};

pub(crate) const SCHEMA_VERSION: i64 = 1;
pub(crate) const DB_FILE: &str = "lobbybox.db";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) id: i64,
    pub(crate) game: String,
    pub(crate) name: String,
    pub(crate) value: i64,
    pub(crate) at: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Added {
    Accepted { rank: u64 },
    Refused(Refusal),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StoreError {
    Busy,
    Closed,
    Failed(String),
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

#[derive(Default)]
pub(crate) struct Health {
    failing_since: AtomicI64,
    last_logged: AtomicI64,
}

impl Health {
    pub(crate) fn failing_since(&self) -> Option<i64> {
        Some(self.failing_since.load(Ordering::Relaxed)).filter(|since| *since != 0)
    }

    fn record(&self, result: Result<(), &rusqlite::Error>, write: bool) {
        let now = crate::util::unix_now();
        match result {
            Ok(()) if write => self.failing_since.store(0, Ordering::Relaxed),
            Ok(()) => {}
            Err(error) => {
                _ = self.failing_since.compare_exchange(
                    0,
                    now,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                );
                if now - self.last_logged.load(Ordering::Relaxed) >= 60 {
                    self.last_logged.store(now, Ordering::Relaxed);
                    crate::log::event(
                        "the database could not be written",
                        &[("error", &error.to_string())],
                    );
                }
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct Store {
    jobs: SyncSender<Job>,
    health: Arc<Health>,
}

#[derive(Debug)]
pub(crate) enum LockError {
    Busy,
    Failed(String),
}

pub(crate) fn lock_data(dir: &Path) -> Result<fs::File, LockError> {
    let path = dir.join("lobbybox.lock");
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .map_err(|error| LockError::Failed(format!("cannot open {}: {error}", path.display())))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => Err(LockError::Busy),
        Err(fs::TryLockError::Error(error)) => Err(LockError::Failed(error.to_string())),
    }
}

pub(crate) fn data_dir_ready(dir: &Path) -> Result<(), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))
}

pub(crate) fn open_connection(path: &Path) -> Result<Connection, String> {
    if !path.exists() {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
    }
    let conn = Connection::open(path).map_err(|error| error.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(|e| e.to_string())?;
    migrate(&conn)?;
    Ok(conn)
}

fn migrate(conn: &Connection) -> Result<(), String> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    match version {
        0 => conn
            .execute_batch(
                "BEGIN;
                 CREATE TABLE scores (
                   id INTEGER PRIMARY KEY,
                   game TEXT NOT NULL,
                   name TEXT NOT NULL,
                   value INTEGER NOT NULL,
                   at INTEGER NOT NULL
                 ) STRICT;
                 CREATE INDEX scores_by_value ON scores (game, value DESC);
                 CREATE INDEX scores_by_time ON scores (game, at);
                 CREATE INDEX scores_by_name ON scores (game, name, at);
                 PRAGMA user_version = 1;
                 COMMIT;",
            )
            .map_err(|e| e.to_string()),
        SCHEMA_VERSION => Ok(()),
        other => Err(format!(
            "the database has version {other}, this program knows version {SCHEMA_VERSION}"
        )),
    }
}

impl Store {
    pub(crate) fn open(dir: &Path) -> Result<Self, String> {
        data_dir_ready(dir)?;
        let mut conn = open_connection(&dir.join(DB_FILE))?;
        let (jobs, inbox) = mpsc::sync_channel::<Job>(512);
        let health = Arc::new(Health::default());
        thread::Builder::new()
            .name("lobbybox-store".into())
            .spawn(move || {
                while let Ok(job) = inbox.recv() {
                    job(&mut conn);
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self { jobs, health })
    }

    async fn run<T: Send + 'static>(
        &self,
        write: bool,
        work: impl FnOnce(&mut Connection) -> Result<T, rusqlite::Error> + Send + 'static,
    ) -> Result<T, StoreError> {
        let (reply, answer) = oneshot::channel();
        let health = Arc::clone(&self.health);
        let job: Job = Box::new(move |conn| {
            let result = work(conn);
            health.record(result.as_ref().map(|_| ()), write);
            _ = reply.send(result);
        });
        match self.jobs.try_send(job) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => return Err(StoreError::Busy),
            Err(TrySendError::Disconnected(_)) => return Err(StoreError::Closed),
        }
        answer
            .await
            .map_err(|_| StoreError::Closed)?
            .map_err(StoreError::from)
    }

    pub(crate) async fn add(
        &self,
        game: String,
        name: String,
        value: i64,
        rules: Rules,
        now: i64,
    ) -> Result<Added, StoreError> {
        self.run(true, move |conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let last_minute: u32 = tx.query_row(
                "SELECT COUNT(*) FROM scores WHERE game = ?1 AND name = ?2 AND at > ?3",
                params![game, name, now - 60],
                |row| row.get(0),
            )?;
            let same: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM scores WHERE game = ?1 AND name = ?2
                   AND value = ?3 AND at > ?4)",
                params![game, name, value, now - i64::from(rules.repeat_seconds)],
                |row| row.get(0),
            )?;
            if let Err(refusal) = rules.check(value, last_minute, same) {
                return Ok(Added::Refused(refusal));
            }
            tx.execute(
                "INSERT INTO scores (game, name, value, at) VALUES (?1, ?2, ?3, ?4)",
                params![game, name, value, now],
            )?;
            let better: i64 = tx.query_row(
                "SELECT COUNT(*) FROM (SELECT MAX(value) AS best FROM scores
                   WHERE game = ?1 GROUP BY name) WHERE best > ?2",
                params![game, value],
                |row| row.get(0),
            )?;
            tx.commit()?;
            Ok(Added::Accepted {
                rank: u64::try_from(better).unwrap_or(0) + 1,
            })
        })
        .await
    }

    pub(crate) async fn top(
        &self,
        game: String,
        since: i64,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Entry>, StoreError> {
        self.run(false, move |conn| {
            let mut statement = conn.prepare(
                "SELECT name, value, at FROM (
                   SELECT name, value, at, ROW_NUMBER() OVER (
                     PARTITION BY name ORDER BY value DESC, at ASC) AS place
                   FROM scores WHERE game = ?1 AND at >= ?2)
                 WHERE place = 1 ORDER BY value DESC, at ASC, name ASC LIMIT ?3 OFFSET ?4",
            )?;
            let rows = statement.query_map(params![game, since, limit, offset], |row| {
                Ok(Entry {
                    id: 0,
                    game: game.clone(),
                    name: row.get(0)?,
                    value: row.get(1)?,
                    at: row.get(2)?,
                })
            })?;
            rows.collect()
        })
        .await
    }

    pub(crate) async fn list(
        &self,
        game: Option<String>,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<Entry>, StoreError> {
        self.run(false, move |conn| {
            let mut statement = conn.prepare(
                "SELECT id, game, name, value, at FROM scores
                 WHERE (?1 IS NULL OR game = ?1) AND id < ?2 ORDER BY id DESC LIMIT ?3",
            )?;
            let rows =
                statement.query_map(params![game, before.unwrap_or(i64::MAX), limit], |row| {
                    Ok(Entry {
                        id: row.get(0)?,
                        game: row.get(1)?,
                        name: row.get(2)?,
                        value: row.get(3)?,
                        at: row.get(4)?,
                    })
                })?;
            rows.collect()
        })
        .await
    }

    pub(crate) async fn delete(&self, id: i64) -> Result<bool, StoreError> {
        self.run(true, move |conn| {
            Ok(conn.execute("DELETE FROM scores WHERE id = ?1", [id])? > 0)
        })
        .await
    }

    pub(crate) async fn prune(
        &self,
        keep: Vec<(String, u32)>,
        now: i64,
    ) -> Result<usize, StoreError> {
        self.run(true, move |conn| {
            let tx = conn.transaction()?;
            let mut removed = 0;
            for (game, days) in keep {
                removed += tx.execute(
                    "DELETE FROM scores WHERE game = ?1 AND at < ?2",
                    params![game, now - i64::from(days) * 86_400],
                )?;
            }
            tx.commit()?;
            Ok(removed)
        })
        .await
    }

    pub(crate) async fn ping(&self) -> Result<(), StoreError> {
        self.run(true, |conn| {
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)
        })
        .await
    }

    pub(crate) fn failing_since(&self) -> Option<i64> {
        self.health.failing_since()
    }

    pub(crate) async fn count(&self) -> Result<i64, StoreError> {
        self.run(false, |conn| {
            conn.query_row("SELECT COUNT(*) FROM scores", [], |row| row.get(0))
        })
        .await
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Checked {
    pub(crate) rows: i64,
    pub(crate) digest: u64,
}

pub(crate) fn check_file(path: &Path) -> Result<Checked, String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let verdict: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if verdict != "ok" {
        return Err(format!(
            "{}: the file is damaged ({verdict})",
            path.display()
        ));
    }
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    if version != SCHEMA_VERSION {
        return Err(format!(
            "{}: not a lobbybox database (version {version}, expected {SCHEMA_VERSION})",
            path.display()
        ));
    }
    let table: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'scores'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if table.is_none() {
        return Err(format!("{}: no table of scores in it", path.display()));
    }
    let mut statement = conn
        .prepare("SELECT id, game, name, value, at FROM scores ORDER BY id")
        .map_err(|error| error.to_string())?;
    let mut rows = 0_i64;
    let mut digest = 0xcbf2_9ce4_8422_2325_u64;
    let mut seen = statement.query([]).map_err(|error| error.to_string())?;
    while let Some(row) = seen.next().map_err(|error| error.to_string())? {
        rows += 1;
        let line = format!(
            "{}|{}|{}|{}|{}\n",
            row.get::<_, i64>(0).map_err(|error| error.to_string())?,
            row.get::<_, String>(1).map_err(|error| error.to_string())?,
            row.get::<_, String>(2).map_err(|error| error.to_string())?,
            row.get::<_, i64>(3).map_err(|error| error.to_string())?,
            row.get::<_, i64>(4).map_err(|error| error.to_string())?,
        );
        for byte in line.bytes() {
            digest = (digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    Ok(Checked { rows, digest })
}

pub(crate) fn backup_to(data: &Path, target: &Path) -> Result<Checked, String> {
    let source = data.join(DB_FILE);
    if !source.exists() {
        return Err(format!("{} does not exist", source.display()));
    }
    if target.exists() {
        return Err(format!("{} exists already", target.display()));
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target)
        .map_err(|error| format!("cannot create {}: {error}", target.display()))?;
    let result = (|| {
        let conn = Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| error.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        let text = target.to_str().ok_or("the target path is not text")?;
        conn.execute("VACUUM INTO ?1", [text])
            .map_err(|error| error.to_string())?;
        let original = check_file(&source)?;
        let copy = check_file(target)?;
        if copy.rows > original.rows {
            return Err("the copy has more rows than the original".to_string());
        }
        Ok(copy)
    })();
    if result.is_err() {
        _ = fs::remove_file(target);
    }
    result
}

fn is_newer(why: &str) -> bool {
    why.split("(version ")
        .nth(1)
        .and_then(|rest| rest.split(',').next())
        .and_then(|number| number.trim().parse::<i64>().ok())
        .is_some_and(|version| version > SCHEMA_VERSION)
}

pub(crate) fn same_content(after: &Checked, wanted: &Checked) -> Result<(), String> {
    if after == wanted {
        Ok(())
    } else {
        Err("the database after the restore does not match the file".to_string())
    }
}

#[derive(Debug)]
pub(crate) struct Restored {
    pub(crate) checked: Checked,
    pub(crate) kept: Option<PathBuf>,
    pub(crate) damaged: Option<PathBuf>,
}

fn free_name(data: &Path, stem: &str) -> PathBuf {
    let now = crate::util::unix_now();
    let mut candidate = data.join(format!("{stem}-{now}"));
    let mut number = 1;
    while candidate.exists() {
        candidate = data.join(format!("{stem}-{now}-{number}"));
        number += 1;
    }
    candidate
}

fn put_aside(destination: &Path, data: &Path) -> Result<PathBuf, String> {
    let aside = free_name(data, &format!("{DB_FILE}.damaged"));
    fs::rename(destination, &aside)
        .map_err(|error| format!("cannot move {} aside: {error}", destination.display()))?;
    for extra in ["-wal", "-shm"] {
        let old = data.join(format!("{DB_FILE}{extra}"));
        if old.exists() {
            let mut name = aside.clone().into_os_string();
            name.push(extra);
            fs::rename(&old, PathBuf::from(name)).map_err(|error| error.to_string())?;
        }
    }
    Ok(aside)
}

pub(crate) fn restore_from(source: &Path, data: &Path) -> Result<Restored, String> {
    let incoming = check_file(source)?;
    data_dir_ready(data)?;
    let destination = data.join(DB_FILE);
    let mut kept = None;
    let mut damaged = None;
    if destination.exists() {
        let present = check_file(&destination);
        if let Err(why) = &present
            && is_newer(why)
        {
            return Err(format!(
                "the database that is there is of a newer version of lobbybox and is left alone: {why}"
            ));
        }
        if present.is_ok() {
            let copy = free_name(data, &format!("{DB_FILE}.before-restore"));
            backup_to(data, &copy)?;
            kept = Some(copy);
        } else {
            match lock_data(data) {
                Ok(_lock) => {}
                Err(LockError::Busy) => {
                    return Err("the database is damaged and a server is running on it: stop the server and run the restore again".to_string());
                }
                Err(LockError::Failed(why)) => return Err(why),
            }
            damaged = Some(put_aside(&destination, data)?);
        }
    }
    let from = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| error.to_string())?;
    let mut to = open_connection(&destination)?;
    to.busy_timeout(std::time::Duration::from_millis(500))
        .map_err(|e| e.to_string())?;
    backup::Backup::new(&from, &mut to)
        .and_then(|copy| copy.run_to_completion(64, std::time::Duration::from_millis(5), None))
        .map_err(|error| format!("could not replace the database: {error}"))?;
    drop(to);
    let after = check_file(&destination)?;
    same_content(&after, &incoming)?;
    Ok(Restored {
        checked: after,
        kept,
        damaged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("lobbybox-store-{name}-{}", std::process::id()));
        _ = fs::remove_dir_all(&path);
        path
    }

    fn rules() -> Rules {
        Rules {
            per_minute: 3,
            ..Rules::default()
        }
    }

    #[tokio::test]
    async fn keeps_scores_and_ranks_the_best_per_name() {
        let path = dir("rank");
        let store = Store::open(&path).unwrap();
        let add =
            |name: &str, value, now| store.add("snake".into(), name.into(), value, rules(), now);
        assert_eq!(
            add("a", 10, 1000).await.unwrap(),
            Added::Accepted { rank: 1 }
        );
        assert_eq!(
            add("b", 20, 1000).await.unwrap(),
            Added::Accepted { rank: 1 }
        );
        assert_eq!(
            add("a", 15, 1001).await.unwrap(),
            Added::Accepted { rank: 2 }
        );
        let top = store.top("snake".into(), 0, 10, 0).await.unwrap();
        let seen: Vec<_> = top.iter().map(|e| (e.name.as_str(), e.value)).collect();
        assert_eq!(seen, [("b", 20), ("a", 15)]);
        assert_eq!(
            store.top("other".into(), 0, 10, 0).await.unwrap(),
            Vec::<Entry>::new()
        );
        assert_eq!(
            store.top("snake".into(), 0, 1, 1).await.unwrap()[0].name,
            "a"
        );
        assert_eq!(
            store.top("snake".into(), 1001, 10, 0).await.unwrap().len(),
            1
        );
        _ = fs::remove_dir_all(&path);
    }

    #[tokio::test]
    async fn refuses_by_the_rules_of_the_game() {
        let path = dir("rules");
        let store = Store::open(&path).unwrap();
        let add = |value, now| store.add("g".into(), "a".into(), value, rules(), now);
        assert_eq!(add(5, 1000).await.unwrap(), Added::Accepted { rank: 1 });
        assert_eq!(add(5, 1010).await.unwrap(), Added::Refused(Refusal::Repeat));
        assert_eq!(add(5, 1700).await.unwrap(), Added::Accepted { rank: 1 });
        assert_eq!(
            add(-1, 1701).await.unwrap(),
            Added::Refused(Refusal::TooLow)
        );
        assert_eq!(
            add(2_000_000, 1701).await.unwrap(),
            Added::Refused(Refusal::TooHigh)
        );
        assert_eq!(add(6, 1701).await.unwrap(), Added::Accepted { rank: 1 });
        assert_eq!(add(7, 1702).await.unwrap(), Added::Accepted { rank: 1 });
        assert_eq!(
            add(8, 1703).await.unwrap(),
            Added::Refused(Refusal::TooMany)
        );
        assert_eq!(add(8, 1800).await.unwrap(), Added::Accepted { rank: 1 });
        _ = fs::remove_dir_all(&path);
    }

    #[tokio::test]
    async fn lists_deletes_and_prunes() {
        let path = dir("admin");
        let store = Store::open(&path).unwrap();
        for (value, now) in [(1, 100), (2, 200), (3, 300)] {
            store
                .add(
                    "g".into(),
                    "a".into(),
                    value,
                    Rules {
                        per_minute: 9,
                        ..Rules::default()
                    },
                    now,
                )
                .await
                .unwrap();
        }
        let all = store.list(None, None, 10).await.unwrap();
        assert_eq!(all.iter().map(|e| e.value).collect::<Vec<_>>(), [3, 2, 1]);
        let page = store
            .list(Some("g".into()), Some(all[0].id), 10)
            .await
            .unwrap();
        assert_eq!(page.len(), 2);
        assert!(store.delete(all[0].id).await.unwrap());
        assert!(!store.delete(all[0].id).await.unwrap());
        assert_eq!(
            store
                .prune(vec![("g".into(), 1)], 86_400 + 250)
                .await
                .unwrap(),
            2
        );
        assert_eq!(store.count().await.unwrap(), 0);
        store.ping().await.unwrap();
        _ = fs::remove_dir_all(&path);
    }

    #[tokio::test]
    async fn backup_and_restore_round_trip_and_keep_a_safety_copy() {
        let path = dir("copy");
        let store = Store::open(&path).unwrap();
        store
            .add("g".into(), "a".into(), 9, rules(), 100)
            .await
            .unwrap();
        let file = path.join("copy.db");
        assert_eq!(backup_to(&path, &file).unwrap().rows, 1);
        assert!(
            backup_to(&path, &file)
                .unwrap_err()
                .contains("exists already")
        );
        store
            .add("g".into(), "b".into(), 10, rules(), 100)
            .await
            .unwrap();
        let restored = restore_from(&file, &path).unwrap();
        assert_eq!(restored.checked.rows, 1);
        assert_eq!(check_file(&restored.kept.unwrap()).unwrap().rows, 2);
        assert_eq!(store.count().await.unwrap(), 1);
        _ = fs::remove_dir_all(&path);
    }

    #[test]
    fn restore_refuses_files_that_are_not_ours_before_changing_anything() {
        let path = dir("refuse");
        data_dir_ready(&path).unwrap();
        let junk = path.join("junk.db");
        fs::write(&junk, b"this is not a database at all, just text").unwrap();
        assert!(restore_from(&junk, &path).is_err());
        assert!(!path.join(DB_FILE).exists());
        let other = path.join("other.db");
        Connection::open(&other)
            .unwrap()
            .execute_batch("CREATE TABLE t (x)")
            .unwrap();
        assert!(
            restore_from(&other, &path)
                .unwrap_err()
                .contains("not a lobbybox database")
        );
        assert!(!path.join(DB_FILE).exists());
        assert!(restore_from(&path.join("missing.db"), &path).is_err());
        _ = fs::remove_dir_all(&path);
    }

    #[test]
    fn a_database_of_a_newer_version_is_refused() {
        let path = dir("newer");
        data_dir_ready(&path).unwrap();
        let conn = Connection::open(path.join(DB_FILE)).unwrap();
        conn.execute_batch("PRAGMA user_version = 9").unwrap();
        drop(conn);
        assert!(Store::open(&path).is_err());
        _ = fs::remove_dir_all(&path);
    }

    #[test]
    fn a_database_waits_for_the_disk() {
        let path = dir("sync");
        data_dir_ready(&path).unwrap();
        let conn = open_connection(&path.join(DB_FILE)).unwrap();
        let sync: i64 = conn
            .query_row("PRAGMA synchronous", [], |row| row.get(0))
            .unwrap();
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!((sync, journal.as_str()), (2, "wal"));
        _ = fs::remove_dir_all(&path);
    }

    #[tokio::test]
    async fn a_full_disk_is_seen_logged_and_forgotten_when_there_is_room() {
        let path = dir("full");
        let store = Store::open(&path).unwrap();
        store
            .add("g".into(), "a".into(), 1, rules(), 100)
            .await
            .unwrap();
        let pages: i64 = store
            .run(false, |conn| {
                conn.query_row("PRAGMA page_count", [], |row| row.get(0))
            })
            .await
            .unwrap();
        store
            .run(true, move |conn| {
                conn.pragma_update(None, "max_page_count", pages)
            })
            .await
            .unwrap();
        assert_eq!(store.failing_since(), None);
        let long = "x".repeat(3000);
        let mut failed = false;
        for number in 0..50 {
            let added = store
                .add(
                    "g".into(),
                    format!("{long}{number}"),
                    number,
                    Rules {
                        per_minute: 600,
                        ..Rules::default()
                    },
                    200 + number,
                )
                .await;
            if matches!(added, Err(StoreError::Failed(_))) {
                failed = true;
                break;
            }
        }
        assert!(failed, "the database ran out of room");
        assert!(store.failing_since().is_some());
        store
            .run(true, |conn| {
                conn.pragma_update(None, "max_page_count", 1_000_000)
            })
            .await
            .unwrap();
        store.ping().await.unwrap();
        assert_eq!(store.failing_since(), None);
        _ = fs::remove_dir_all(&path);
    }

    #[test]
    fn the_content_of_two_databases_is_compared_and_not_only_the_number_of_rows() {
        let one = dir("digest-one");
        let two = dir("digest-two");
        for (path, name) in [(&one, "Calm Fox"), (&two, "Kind Seal")] {
            data_dir_ready(path).unwrap();
            let conn = open_connection(&path.join(DB_FILE)).unwrap();
            conn.execute(
                "INSERT INTO scores (game, name, value, at) VALUES ('g', ?1, 1, 1)",
                [name],
            )
            .unwrap();
        }
        let (a, b) = (
            check_file(&one.join(DB_FILE)).unwrap(),
            check_file(&two.join(DB_FILE)).unwrap(),
        );
        assert_eq!(a.rows, b.rows);
        assert_ne!(a.digest, b.digest);
        assert!(same_content(&a, &a).is_ok());
        assert!(same_content(&a, &b).is_err());
        _ = fs::remove_dir_all(&one);
        _ = fs::remove_dir_all(&two);
    }
}
