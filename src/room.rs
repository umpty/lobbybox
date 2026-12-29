use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::value::RawValue;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant as Clock, sleep_until};

use crate::limits::Bucket;
use crate::names::{self, NameError};
use crate::protocol::{self, JoinedView, Member, To};
use crate::util::{hex, random_bytes, same_secret};

const MAKER: u32 = 1;

pub(crate) struct Meta {
    pub(crate) game: String,
    pub(crate) code: String,
    pub(crate) public: bool,
    pub(crate) max: u32,
    pub(crate) players: AtomicU32,
    pub(crate) taken: AtomicU32,
    pub(crate) present: AtomicU32,
    pub(crate) messages: AtomicU64,
    pub(crate) sleeping_since: std::sync::atomic::AtomicI64,
    pub(crate) created: Instant,
}

pub(crate) struct Conn {
    pub(crate) id: u64,
    pub(crate) outbox: mpsc::Sender<Arc<str>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refuse {
    Full,
    Name(NameError),
    NoRoomOrSecret,
}

pub(crate) enum Cmd {
    Join {
        conn: Conn,
        name: Option<String>,
        reply: oneshot::Sender<Result<u32, Refuse>>,
    },
    Back {
        conn: Conn,
        secret: String,
        reply: oneshot::Sender<Result<u32, Refuse>>,
    },
    Send {
        player: u32,
        conn: u64,
        to: To,
        n: Option<u64>,
        data: Box<RawValue>,
    },
    Refuse {
        player: u32,
        conn: u64,
        n: u64,
        kind: &'static str,
        message: &'static str,
    },
    Evict,
    Leave {
        player: u32,
        conn: u64,
    },
    Gone {
        player: u32,
        conn: u64,
    },
}

#[derive(Clone)]
pub(crate) struct Handle {
    pub(crate) commands: mpsc::Sender<Cmd>,
    pub(crate) meta: Arc<Meta>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Settings {
    pub(crate) hold: Duration,
    pub(crate) sleep: Duration,
    pub(crate) max_message: usize,
    pub(crate) free_names: bool,
    pub(crate) room_rate: f64,
    pub(crate) inbox: usize,
}

struct Player {
    id: u32,
    name: String,
    secret: String,
    conn: Option<Conn>,
    keep_until: Option<Clock>,
    away_since: Option<Clock>,
    last_n: u64,
}

struct Room {
    slept_at: Option<Clock>,
    asleep: bool,
    on_sleep: Box<dyn Fn() + Send>,
    loaned_from: Option<u32>,
    meta: Arc<Meta>,
    settings: Settings,
    players: Vec<Player>,
    host: u32,
    next_id: u32,
    seq: u64,
    bucket: Bucket,
}

pub(crate) fn spawn(
    code: String,
    game: String,
    public: bool,
    max: u32,
    settings: Settings,
    on_sleep: impl Fn() + Send + 'static,
    on_close: impl FnOnce() + Send + 'static,
) -> Handle {
    let now = Instant::now();
    let meta = Arc::new(Meta {
        game,
        code,
        public,
        max,
        players: AtomicU32::new(0),
        taken: AtomicU32::new(0),
        present: AtomicU32::new(0),
        messages: AtomicU64::new(0),
        sleeping_since: std::sync::atomic::AtomicI64::new(0),
        created: now,
    });
    let (commands, inbox) = mpsc::channel(settings.inbox);
    let room = Room {
        asleep: false,
        slept_at: None,
        on_sleep: Box::new(on_sleep),
        meta: Arc::clone(&meta),
        settings,
        players: Vec::new(),
        host: 0,
        loaned_from: None,
        next_id: 1,
        seq: 0,
        bucket: Bucket::new(settings.room_rate, settings.room_rate * 2.0, now),
    };
    tokio::spawn(async move {
        room.run(inbox).await;
        on_close();
    });
    Handle { commands, meta }
}

impl Room {
    async fn run(mut self, mut inbox: mpsc::Receiver<Cmd>) {
        loop {
            let deadline = self.next_expiry();
            tokio::select! {
                command = inbox.recv() => match command {
                    Some(command) => {
                        self.handle(command);
                        tokio::task::yield_now().await;
                    }
                    None => break,
                },
                () = async {
                    match deadline {
                        Some(at) => sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => self.expire(Clock::now()),
            }
            self.publish();
            self.rest();
            if self.players.is_empty() {
                break;
            }
        }
        inbox.close();
    }

    fn publish(&self) {
        let here = self
            .players
            .iter()
            .filter(|player| player.conn.is_some())
            .count();
        let count = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
        let now = Clock::now();
        let free = self
            .players
            .iter()
            .filter(|player| self.free_from(player).is_some_and(|from| from <= now))
            .count();
        self.meta
            .players
            .store(count(self.players.len()), Ordering::Relaxed);
        self.meta
            .taken
            .store(count(self.players.len() - free), Ordering::Relaxed);
        self.meta
            .present
            .store(u32::try_from(here).unwrap_or(u32::MAX), Ordering::Relaxed);
    }

    fn rest(&mut self) {
        let asleep =
            !self.players.is_empty() && self.players.iter().all(|player| player.conn.is_none());
        if asleep && !self.asleep {
            self.meta
                .sleeping_since
                .store(crate::util::unix_now().max(1), Ordering::Relaxed);
            self.asleep = true;
            (self.on_sleep)();
        } else if !asleep && self.asleep {
            self.meta.sleeping_since.store(0, Ordering::Relaxed);
            self.asleep = false;
        }
    }

    fn handle(&mut self, command: Cmd) {
        match command {
            Cmd::Join { conn, name, reply } => {
                _ = reply.send(self.join(conn, name.as_deref()));
            }
            Cmd::Back {
                conn,
                secret,
                reply,
            } => {
                _ = reply.send(self.back(conn, &secret));
            }
            Cmd::Send {
                player,
                conn,
                to,
                n,
                data,
            } => self.relay(player, conn, to, n, &data),
            Cmd::Refuse {
                player,
                conn,
                n,
                kind,
                message,
            } => self.refuse(player, conn, n, kind, message),
            Cmd::Evict => {
                if self.players.iter().all(|player| player.conn.is_none()) {
                    self.players.clear();
                }
            }
            Cmd::Leave { player, conn } => {
                if self.owns(player, conn) {
                    self.remove(player);
                }
            }
            Cmd::Gone { player, conn } => {
                if let Some(index) = self.index_of(player).filter(|_| self.owns(player, conn)) {
                    self.lose(index);
                }
            }
        }
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.players.iter().position(|player| player.id == id)
    }

    fn owns(&self, id: u32, conn: u64) -> bool {
        self.players
            .iter()
            .find(|player| player.id == id)
            .and_then(|player| player.conn.as_ref())
            .is_some_and(|current| current.id == conn)
    }

    fn snapshot(&self, index: usize, back: bool) -> Arc<str> {
        let members: Vec<Member<'_>> = self
            .players
            .iter()
            .map(|player| Member {
                id: player.id,
                name: &player.name,
                here: player.conn.is_some(),
            })
            .collect();
        let player = &self.players[index];
        protocol::joined(&JoinedView {
            code: &self.meta.code,
            game: &self.meta.game,
            you: player.id,
            name: &player.name,
            secret: &player.secret,
            host: self.host,
            public: self.meta.public,
            hold: self.settings.hold.as_secs(),
            sleep: self.settings.sleep.as_secs(),
            last_n: player.last_n,
            max: self.settings.max_message,
            back,
            players: &members,
        })
    }

    fn join(&mut self, conn: Conn, name: Option<&str>) -> Result<u32, Refuse> {
        let nobody_was_here = self.players.iter().all(|player| player.conn.is_none());
        if u32::try_from(self.players.len()).unwrap_or(u32::MAX) >= self.meta.max {
            let gone = self.longest_gone(Clock::now()).ok_or(Refuse::Full)?;
            self.remove(gone);
        }
        let name = names::resolve(name, self.settings.free_names, |candidate| {
            self.players.iter().any(|player| player.name == candidate)
        })
        .map_err(Refuse::Name)?;
        let id = self.next_id;
        self.next_id += 1;
        self.players.push(Player {
            id,
            name: name.clone(),
            secret: hex(&random_bytes::<24>()),
            conn: Some(conn),
            keep_until: None,
            away_since: None,
            last_n: 0,
        });
        if nobody_was_here {
            self.wake();
        }
        let index = self.players.len() - 1;
        self.fix_host(false);
        let welcome = self.snapshot(index, false);
        self.push(index, welcome);
        self.broadcast(Some(id), &protocol::event("join", id, Some(&name)));
        Ok(id)
    }

    fn back(&mut self, conn: Conn, secret: &str) -> Result<u32, Refuse> {
        let mut found = None;
        for (index, player) in self.players.iter().enumerate() {
            if same_secret(&player.secret, secret) {
                found = Some(index);
            }
        }
        let index = found.ok_or(Refuse::NoRoomOrSecret)?;
        let id = self.players[index].id;
        let nobody_was_here = self.players.iter().all(|player| player.conn.is_none());
        if let Some(old) = self.players[index].conn.as_ref() {
            _ = old.outbox.try_send(protocol::replaced());
        }
        self.players[index].conn = Some(conn);
        self.players[index].keep_until = None;
        self.players[index].away_since = None;
        if nobody_was_here {
            self.wake();
        }
        if self.loaned_from == Some(id) {
            self.loaned_from = None;
            self.host = id;
            self.broadcast(Some(id), &protocol::event("host", id, None));
        }
        self.fix_host(false);
        let welcome = self.snapshot(index, true);
        self.push(index, welcome);
        self.broadcast(Some(id), &protocol::event("back", id, None));
        Ok(id)
    }

    fn push(&mut self, index: usize, text: Arc<str>) -> bool {
        let Some(conn) = self.players[index].conn.as_ref() else {
            return false;
        };
        if let Ok(()) = conn.outbox.try_send(text) {
            true
        } else {
            self.lose(index);
            false
        }
    }

    fn broadcast(&mut self, except: Option<u32>, text: &Arc<str>) {
        let ids: Vec<u32> = self
            .players
            .iter()
            .filter(|player| player.conn.is_some() && Some(player.id) != except)
            .map(|player| player.id)
            .collect();
        for id in ids {
            if let Some(index) = self.index_of(id) {
                self.push(index, Arc::clone(text));
            }
        }
    }

    fn lose(&mut self, index: usize) {
        if self.players[index].conn.take().is_none() {
            return;
        }
        let now = Clock::now();
        self.players[index].keep_until = Some(now + self.settings.hold);
        self.players[index].away_since = Some(now);
        let id = self.players[index].id;
        self.broadcast(None, &protocol::event("away", id, None));
        self.fix_host(true);
        self.sleep_if_empty();
    }

    fn sleep_if_empty(&mut self) {
        if self.slept_at.is_some()
            || self.players.is_empty()
            || self.players.iter().any(|player| player.conn.is_some())
        {
            return;
        }
        let now = Clock::now();
        self.slept_at = Some(now);
        for player in &mut self.players {
            let until = now + self.settings.sleep;
            player.keep_until = Some(player.keep_until.map_or(until, |old| old.max(until)));
        }
    }

    /// Somebody is here again. After a gap shorter than the hold nothing has changed for the
    /// others: their places end when they would have ended. The place of the maker always waits.
    fn wake(&mut self) {
        let Some(slept_at) = self.slept_at.take() else {
            return;
        };
        if Clock::now().duration_since(slept_at) >= self.settings.hold {
            return;
        }
        for player in &mut self.players {
            if let Some(away_since) = player.away_since.filter(|_| player.id != MAKER) {
                player.keep_until = Some(away_since + self.settings.hold);
            }
        }
    }

    /// When a place may go to a newcomer who finds the room full.
    fn free_from(&self, player: &Player) -> Option<Clock> {
        player
            .away_since
            .filter(|_| player.id != MAKER)
            .map(|since| since + self.settings.hold)
    }

    fn longest_gone(&self, now: Clock) -> Option<u32> {
        self.players
            .iter()
            .filter_map(|player| Some((self.free_from(player)?, player.id)))
            .filter(|(from, _)| *from <= now)
            .min()
            .map(|(_, id)| id)
    }

    fn remove(&mut self, id: u32) {
        let Some(index) = self.index_of(id) else {
            return;
        };
        self.players.remove(index);
        if self.loaned_from == Some(id) {
            self.loaned_from = None;
        }
        self.broadcast(None, &protocol::event("left", id, None));
        self.fix_host(true);
        self.sleep_if_empty();
    }

    fn fix_host(&mut self, announce: bool) {
        let present = |player: &&Player| player.conn.is_some();
        let host_here = self
            .players
            .iter()
            .filter(present)
            .any(|player| player.id == self.host);
        if host_here {
            return;
        }
        let next = self
            .players
            .iter()
            .find(present)
            .or_else(|| {
                self.players
                    .iter()
                    .find(|player| player.id == self.host)
                    .or(self.players.first())
            })
            .map(|player| player.id);
        if let Some(next) = next.filter(|next| *next != self.host) {
            let old = self.host;
            let old_is_away = self
                .players
                .iter()
                .any(|player| player.id == old && player.conn.is_none());
            let next_is_here = self
                .players
                .iter()
                .any(|player| player.id == next && player.conn.is_some());
            if old != 0 && old_is_away && next_is_here && self.loaned_from.is_none() {
                self.loaned_from = Some(old);
            }
            self.host = next;
            if announce || self.players.iter().filter(present).count() > 1 {
                self.broadcast(None, &protocol::event("host", next, None));
            }
        }
    }

    fn next_expiry(&self) -> Option<Clock> {
        if self.players.is_empty() {
            return Some(Clock::from_std(self.meta.created) + Duration::from_secs(10));
        }
        let now = Clock::now();
        self.players
            .iter()
            .flat_map(|player| {
                let free_from = self.free_from(player).filter(|from| *from > now);
                [player.keep_until, free_from]
            })
            .flatten()
            .min()
    }

    fn expire(&mut self, now: Clock) {
        let gone: Vec<u32> = self
            .players
            .iter()
            .filter(|player| {
                player.conn.is_none() && player.keep_until.is_some_and(|until| until <= now)
            })
            .map(|player| player.id)
            .collect();
        for id in gone {
            self.remove(id);
        }
    }

    fn refuse(
        &mut self,
        player: u32,
        conn: u64,
        n: u64,
        kind: &'static str,
        message: &'static str,
    ) {
        if !self.owns(player, conn) {
            return;
        }
        let Some(sender) = self.index_of(player) else {
            return;
        };
        let last = self.players[sender].last_n;
        if n <= last {
            self.push(sender, protocol::ack(n));
        } else if n == last + 1 {
            self.players[sender].last_n = n;
            self.push(sender, protocol::refused(n, kind, message));
        } else {
            self.push(
                sender,
                protocol::failure("again", "an earlier message is missing: send from there"),
            );
        }
    }

    fn relay(&mut self, player: u32, conn: u64, to: To, n: Option<u64>, data: &RawValue) {
        if !self.owns(player, conn) {
            return;
        }
        let Some(sender) = self.index_of(player) else {
            return;
        };
        if let Some(n) = n {
            let last = self.players[sender].last_n;
            if n <= last {
                self.push(sender, protocol::ack(n));
                return;
            }
            if n > last + 1 {
                self.push(
                    sender,
                    protocol::failure("again", "an earlier message is missing: send from there"),
                );
                return;
            }
        }
        if !self.bucket.take(Instant::now()) {
            self.push(
                sender,
                protocol::failure("busy", "the room gets too many messages"),
            );
            return;
        }
        let targets: Vec<u32> = match to {
            To::All => self
                .players
                .iter()
                .filter(|p| p.conn.is_some())
                .map(|p| p.id)
                .collect(),
            To::Host => vec![self.host],
            To::Player(id) => vec![id],
        };
        let present: Vec<u32> = targets
            .into_iter()
            .filter(|id| self.players.iter().any(|p| p.id == *id && p.conn.is_some()))
            .collect();
        if let Some(n) = n {
            self.players[sender].last_n = n;
        }
        if present.is_empty() {
            let told = match n {
                Some(n) => protocol::refused(n, "no_player", "nobody to receive it"),
                None => protocol::failure("no_player", "nobody to receive it"),
            };
            self.push(sender, told);
            return;
        }
        if let Some(n) = n {
            self.push(sender, protocol::ack(n));
        }
        self.seq += 1;
        self.meta.messages.fetch_add(1, Ordering::Relaxed);
        let text = protocol::delivery(self.seq, player, &to.label(), data);
        for id in present {
            if let Some(index) = self.index_of(id) {
                self.push(index, Arc::clone(&text));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    fn settings() -> Settings {
        Settings {
            hold: Duration::from_secs(60),
            sleep: Duration::from_mins(30),
            max_message: 16384,
            free_names: false,
            room_rate: 1000.0,
            inbox: 64,
        }
    }

    fn conn(id: u64) -> (Conn, mpsc::Receiver<Arc<str>>) {
        let (outbox, inbox) = mpsc::channel(64);
        (Conn { id, outbox }, inbox)
    }

    async fn join(handle: &Handle, id: u64) -> (u32, mpsc::Receiver<Arc<str>>) {
        let (conn, inbox) = conn(id);
        let (reply, answer) = oneshot::channel();
        handle
            .commands
            .send(Cmd::Join {
                conn,
                name: None,
                reply,
            })
            .await
            .unwrap();
        (answer.await.unwrap().unwrap(), inbox)
    }

    #[tokio::test]
    async fn the_end_of_an_old_connection_does_not_touch_the_player_who_came_back() {
        let handle = spawn(
            "BCDF".into(),
            "g".into(),
            false,
            8,
            settings(),
            || {},
            || {},
        );
        let (player, mut first) = join(&handle, 1).await;
        let secret = {
            let text = first.recv().await.unwrap();
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            value["secret"].as_str().unwrap().to_string()
        };
        let (second_conn, _second_inbox) = conn(2);
        let (reply, answer) = oneshot::channel();
        handle
            .commands
            .send(Cmd::Back {
                conn: second_conn,
                secret,
                reply,
            })
            .await
            .unwrap();
        assert_eq!(answer.await.unwrap().unwrap(), player);
        handle
            .commands
            .send(Cmd::Gone { player, conn: 1 })
            .await
            .unwrap();
        let (_third, _third_inbox) = join(&handle, 3).await;
        let (_fourth, _fourth_inbox) = join(&handle, 4).await;
        assert_eq!(
            handle.meta.present.load(Ordering::Relaxed),
            2,
            "the player who came back and the third are here"
        );
        handle
            .commands
            .send(Cmd::Gone { player, conn: 2 })
            .await
            .unwrap();
        let (_fifth, _fifth_inbox) = join(&handle, 5).await;
        let (_sixth, _sixth_inbox) = join(&handle, 6).await;
        assert_eq!(
            handle.meta.present.load(Ordering::Relaxed),
            3,
            "the end of the current connection does count"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_maker_locks_the_phone_the_friend_comes_after_five_minutes_the_maker_after_six() {
        let config = crate::config::Config::new(
            std::path::PathBuf::new(),
            std::collections::BTreeMap::new(),
            Vec::new(),
        );
        let kept = Settings {
            hold: config.hold,
            sleep: config.sleep,
            ..settings()
        };
        let handle = spawn("BCDF".into(), "g".into(), false, 2, kept, || {}, || {});
        let (maker, mut first) = join(&handle, 1).await;
        let welcome: serde_json::Value =
            serde_json::from_str(&first.recv().await.unwrap()).unwrap();
        let secret = welcome["secret"].as_str().unwrap().to_string();
        handle
            .commands
            .send(Cmd::Gone {
                player: maker,
                conn: 1,
            })
            .await
            .unwrap();

        tokio::time::sleep(Duration::from_mins(5)).await;
        let (friend, mut second) = join(&handle, 2).await;
        let seen: serde_json::Value = serde_json::from_str(&second.recv().await.unwrap()).unwrap();
        assert_eq!(seen["players"].as_array().unwrap().len(), 2);
        assert_eq!(seen["host"], friend);

        tokio::time::sleep(Duration::from_secs(60)).await;
        let (conn, mut third) = conn(3);
        let (reply, answer) = oneshot::channel();
        handle
            .commands
            .send(Cmd::Back {
                conn,
                secret,
                reply,
            })
            .await
            .unwrap();
        assert_eq!(answer.await.unwrap().unwrap(), maker);
        let back: serde_json::Value = serde_json::from_str(&third.recv().await.unwrap()).unwrap();
        assert_eq!(back["host"], maker, "the maker is host again");
        assert_eq!(back["players"].as_array().unwrap().len(), 2);
    }
}
