use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{MissedTickBehavior, interval, timeout};

use crate::app::App;
use crate::limits::Bucket;
use crate::names::NameError;
use crate::protocol::{self, Request};
use crate::room::{Cmd, Conn, Handle, Refuse};

const STRIKES: u32 = 20;
const HARD: f64 = 10.0;

enum Ended {
    Closed,
    Left,
    Dropped,
}

async fn write(socket: &mut WebSocket, wait: Duration, message: Message) -> bool {
    matches!(timeout(wait, socket.send(message)).await, Ok(Ok(())))
}

async fn close(socket: &mut WebSocket, wait: Duration, code: u16, reason: &str) {
    let frame = CloseFrame {
        code,
        reason: reason.to_string().into(),
    };
    _ = timeout(wait, socket.send(Message::Close(Some(frame)))).await;
}

async fn refuse(socket: &mut WebSocket, wait: Duration, kind: &str, message: &str) {
    write(
        socket,
        wait,
        Message::Text(protocol::failure(kind, message).as_ref().into()),
    )
    .await;
    close(socket, wait, 1008, kind).await;
}

async fn first_request(
    socket: &mut WebSocket,
    limit: usize,
) -> Result<Request, (&'static str, &'static str)> {
    loop {
        match socket.recv().await {
            Some(Ok(Message::Text(text))) => {
                if text.len() > limit {
                    return Err(("too_big", "the first message is too long"));
                }
                return match protocol::parse(&text) {
                    Ok(request @ (Request::Join { .. } | Request::Back { .. })) => Ok(request),
                    Ok(_) => Err(("bad_message", "join first")),
                    Err(why) => Err(("bad_message", why)),
                };
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Ok(Message::Binary(_))) => return Err(("bad_message", "text only")),
            Some(Ok(Message::Close(_)) | Err(_)) | None => return Err(("closed", "")),
        }
    }
}

struct Seated {
    handle: Handle,
    player: u32,
    conn: u64,
    outbox: mpsc::Receiver<Arc<str>>,
}

async fn room_for_join(
    socket: &mut WebSocket,
    app: &Arc<App>,
    address: IpAddr,
    game: &str,
    code: Option<String>,
    public: bool,
) -> Option<Handle> {
    let Some(text) = code else {
        let max = app
            .config
            .games
            .get(game)
            .map_or(8, |rules| rules.max_players);
        let owner = crate::limits::key(address);
        let slot = app.limits.room(address, Instant::now()).or_else(|_| {
            app.hub.make_way(owner);
            app.limits.room(address, Instant::now())
        });
        let created = slot.map_err(|_| ()).and_then(|slot| {
            app.hub
                .create(game, public, max, owner, slot)
                .map_err(|_| ())
        });
        return if let Ok(created) = created {
            app.stats.rooms_created.fetch_add(1, Ordering::Relaxed);
            Some(created)
        } else {
            refuse(
                socket,
                app.config.write_timeout,
                "busy",
                "no more rooms can be made now",
            )
            .await;
            None
        };
    };
    room_by_code(socket, app, address, game, &text, "no such room", true).await
}

async fn room_by_code(
    socket: &mut WebSocket,
    app: &Arc<App>,
    address: IpAddr,
    game: &str,
    text: &str,
    message: &str,
    guess: bool,
) -> Option<Handle> {
    let found = crate::codes::parse(text).and_then(|code| app.hub.find(&code, game));
    if found.is_none() {
        if guess {
            app.limits.fail(address, Instant::now());
        }
        refuse(socket, app.config.write_timeout, "no_room", message).await;
    }
    found
}

async fn await_place(
    socket: &mut WebSocket,
    app: &Arc<App>,
    address: IpAddr,
    now: Instant,
    reply: oneshot::Receiver<Result<u32, Refuse>>,
) -> Option<u32> {
    let answer = timeout(Duration::from_secs(3), reply).await;
    if let Ok(Ok(Ok(player))) = answer {
        return Some(player);
    }
    let (kind, message) = match answer {
        Ok(Ok(Err(Refuse::Full))) => ("room_full", "the room is full"),
        Ok(Ok(Err(Refuse::Name(NameError::Invalid)))) => {
            ("name_invalid", "that name is not allowed")
        }
        Ok(Ok(Err(Refuse::Name(NameError::Taken)))) => {
            ("name_taken", "that name is taken in this room")
        }
        _ => {
            app.limits.fail(address, now);
            ("no_room", "no such room or wrong secret")
        }
    };
    refuse(socket, app.config.write_timeout, kind, message).await;
    None
}

async fn seat(
    socket: &mut WebSocket,
    app: &Arc<App>,
    address: IpAddr,
    request: Request,
) -> Option<Seated> {
    let now = Instant::now();
    if let Err(denied) = app.limits.join(address, now) {
        app.stats.refused.fetch_add(1, Ordering::Relaxed);
        refuse(
            socket,
            app.config.write_timeout,
            "too_fast",
            &format!("try again in {} seconds", denied.retry_after),
        )
        .await;
        return None;
    }
    let (Request::Join { game, .. } | Request::Back { game, .. }) = &request else {
        return None;
    };
    let game = game.clone();
    if !app.config.games.contains_key(&game) {
        app.limits.fail(address, now);
        refuse(socket, app.config.write_timeout, "no_game", "no such game").await;
        return None;
    }
    let (outbox_tx, outbox) = mpsc::channel(app.config.outbox);
    let conn = Conn {
        id: app.next_conn.fetch_add(1, Ordering::Relaxed),
        outbox: outbox_tx,
    };
    let conn_id = conn.id;
    let (reply_tx, reply_rx) = oneshot::channel();
    let (handle, command) = match request {
        Request::Join {
            name, code, public, ..
        } => {
            let handle = room_for_join(socket, app, address, &game, code, public).await?;
            (
                handle,
                Cmd::Join {
                    conn,
                    name,
                    reply: reply_tx,
                },
            )
        }
        Request::Back { code, secret, .. } => {
            let handle = room_by_code(
                socket,
                app,
                address,
                &game,
                &code,
                "no such room or wrong secret",
                false,
            )
            .await?;
            (
                handle,
                Cmd::Back {
                    conn,
                    secret,
                    reply: reply_tx,
                },
            )
        }
        _ => return None,
    };
    if timeout(Duration::from_secs(3), handle.commands.send(command))
        .await
        .is_err()
    {
        refuse(
            socket,
            app.config.write_timeout,
            "busy",
            "the room does not answer",
        )
        .await;
        return None;
    }
    let player = await_place(socket, app, address, now, reply_rx).await?;
    app.stats.joins.fetch_add(1, Ordering::Relaxed);
    Some(Seated {
        handle,
        player,
        conn: conn_id,
        outbox,
    })
}

pub(crate) async fn run(mut socket: WebSocket, app: Arc<App>, address: IpAddr) {
    app.stats.sockets.fetch_add(1, Ordering::Relaxed);
    talk_to(&mut socket, &app, address).await;
    app.stats.sockets.fetch_sub(1, Ordering::Relaxed);
}

async fn talk_to(socket: &mut WebSocket, app: &Arc<App>, address: IpAddr) {
    let request = match timeout(
        app.config.join_timeout,
        first_request(socket, app.config.pre_join_max),
    )
    .await
    {
        Ok(Ok(request)) => request,
        Ok(Err(("closed", _))) => return,
        Ok(Err((kind, message))) => {
            app.limits.fail(address, Instant::now());
            refuse(socket, app.config.write_timeout, kind, message).await;
            return;
        }
        Err(_) => {
            refuse(
                socket,
                app.config.write_timeout,
                "too_slow",
                "no first message",
            )
            .await;
            return;
        }
    };
    let Some(mut seated) = seat(socket, app, address, request).await else {
        return;
    };
    let ended = talk(socket, app, address, &mut seated).await;
    match ended {
        Ended::Left => {
            _ = timeout(
                Duration::from_secs(2),
                seated.handle.commands.send(Cmd::Leave {
                    player: seated.player,
                    conn: seated.conn,
                }),
            )
            .await;
            close(socket, app.config.write_timeout, 1000, "left").await;
        }
        Ended::Closed => {
            _ = timeout(
                Duration::from_secs(2),
                seated.handle.commands.send(Cmd::Gone {
                    player: seated.player,
                    conn: seated.conn,
                }),
            )
            .await;
        }
        Ended::Dropped => close(socket, app.config.write_timeout, 1013, "dropped").await,
    }
}

fn amount(length: usize) -> f64 {
    f64::from(u32::try_from(length).unwrap_or(u32::MAX))
}

pub(crate) struct Pace {
    messages: Bucket,
    bytes: Bucket,
    flood_messages: Bucket,
    flood_bytes: Bucket,
    strikes: u32,
    last_strike: Instant,
    last_notice: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Pass {
    Fine,
    Slowed,
    Flood,
}

impl Pace {
    pub(crate) fn new(rate: u32, bytes_per_second: u32, max_message: usize, now: Instant) -> Self {
        let rate = f64::from(rate);
        let byte_rate = f64::from(bytes_per_second);
        let biggest = amount(max_message);
        Self {
            messages: Bucket::new(rate, rate * 2.0, now),
            bytes: Bucket::new(byte_rate, (byte_rate * 4.0).max(biggest), now),
            flood_messages: Bucket::new(rate * HARD, rate * HARD * 2.0, now),
            flood_bytes: Bucket::new(byte_rate * HARD, (byte_rate * HARD * 4.0).max(biggest), now),
            strikes: 0,
            last_strike: now,
            last_notice: None,
        }
    }

    pub(crate) fn allows(&mut self, length: usize, now: Instant) -> Pass {
        let size = amount(length);
        let calm_messages = self.messages.take(now);
        let calm_bytes = self.bytes.take_many(size, now);
        let flood_messages = self.flood_messages.take(now);
        let flood_bytes = self.flood_bytes.take_many(size, now);
        if !(flood_messages && flood_bytes) {
            return Pass::Flood;
        }
        if !(calm_messages && calm_bytes) {
            return Pass::Slowed;
        }
        if now.duration_since(self.last_strike) > Duration::from_secs(5) {
            self.strikes = 0;
        }
        Pass::Fine
    }

    pub(crate) fn strike(&mut self, now: Instant) -> bool {
        if now.duration_since(self.last_strike) > Duration::from_secs(5) {
            self.strikes = 0;
        }
        self.strikes += 1;
        self.last_strike = now;
        self.strikes >= STRIKES
    }

    pub(crate) fn notice_due(&mut self, now: Instant) -> bool {
        let due = self
            .last_notice
            .is_none_or(|before| now.duration_since(before) > Duration::from_secs(1));
        if due {
            self.last_notice = Some(now);
        }
        due
    }
}

enum Verdict {
    Fine,
    Refused(u64, &'static str, &'static str),
    Complain(&'static str, &'static str),
    End(Ended),
}

fn refusal(n: Option<u64>, kind: &'static str, message: &'static str) -> Verdict {
    match n {
        Some(n) => Verdict::Refused(n, kind, message),
        None => Verdict::Complain(kind, message),
    }
}

fn judge(allow_links: bool, seated: &Seated, text: &str) -> Verdict {
    match protocol::parse(text) {
        Ok(Request::Leave) => Verdict::End(Ended::Left),
        Ok(Request::Send { to, n, data }) => {
            let linked =
                serde_json::from_str::<Value>(data.get()).map(|value| protocol::has_link(&value));
            match linked {
                Err(_) => refusal(n, "bad_message", "the data is not valid"),
                Ok(true) if !allow_links => refusal(n, "link", "links are not passed on"),
                Ok(_) => {
                    let command = Cmd::Send {
                        player: seated.player,
                        conn: seated.conn,
                        to,
                        n,
                        data,
                    };
                    match seated.handle.commands.try_send(command) {
                        Ok(()) => Verdict::Fine,
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            Verdict::Complain("busy", "the room is busy")
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => Verdict::End(Ended::Dropped),
                    }
                }
            }
        }
        Ok(Request::Join { .. } | Request::Back { .. }) => {
            Verdict::Complain("bad_message", "you are in a room")
        }
        Err(why) => Verdict::Complain("bad_message", why),
    }
}

async fn talk(
    socket: &mut WebSocket,
    app: &Arc<App>,
    address: IpAddr,
    seated: &mut Seated,
) -> Ended {
    let started = Instant::now();
    let wait = app.config.write_timeout;
    let mut pace = Pace::new(
        app.config.rate,
        app.config.bytes_per_second,
        app.config.max_message,
        started,
    );
    let mut last_heard = started;
    let mut ticker = interval(app.config.ping_every);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            outgoing = seated.outbox.recv() => {
                let Some(text) = outgoing else { return Ended::Dropped };
                if !write(socket, wait, Message::Text(text.as_ref().into())).await {
                    return Ended::Closed;
                }
            }
            _ = ticker.tick() => {
                if last_heard.elapsed() > app.config.silence
                    || !write(socket, wait, Message::Ping(Vec::new().into())).await
                {
                    return Ended::Closed;
                }
            }
            incoming = socket.recv() => {
                let Some(Ok(message)) = incoming else { return Ended::Closed };
                last_heard = Instant::now();
                let text = match message {
                    Message::Text(text) => text,
                    Message::Ping(_) | Message::Pong(_) => continue,
                    Message::Binary(_) => {
                        close(socket, wait, 1003, "text only").await;
                        return Ended::Closed;
                    }
                    Message::Close(_) => return Ended::Closed,
                };
                let now = Instant::now();
                let (kind, message) = match pace.allows(text.len(), now) {
                    Pass::Fine => match judge(app.config.allow_links, seated, &text) {
                        Verdict::Fine => continue,
                        Verdict::End(ended) => return ended,
                        Verdict::Complain(kind, message) => {
                            if kind == "bad_message" && pace.strike(now) {
                                return banned(socket, app, address, now).await;
                            }
                            (kind, message)
                        }
                        Verdict::Refused(n, kind, message) => {
                            let command = Cmd::Refuse {
                                player: seated.player,
                                conn: seated.conn,
                                n,
                                kind,
                                message,
                            };
                            match seated.handle.commands.try_send(command) {
                                Ok(()) => continue,
                                Err(mpsc::error::TrySendError::Full(_)) => {
                                    ("busy", "the room is busy")
                                }
                                Err(mpsc::error::TrySendError::Closed(_)) => {
                                    return Ended::Dropped;
                                }
                            }
                        }
                    },
                    Pass::Slowed => ("slowed", "slow down: that message was dropped"),
                    Pass::Flood => {
                        if pace.strike(now) {
                            return banned(socket, app, address, now).await;
                        }
                        ("rate", "slow down: that message was dropped")
                    }
                };
                let told_always = kind == "slowed";
                let kind = if kind == "slowed" { "rate" } else { kind };
                if (kind != "rate" || told_always || pace.notice_due(now))
                    && !write(
                        socket,
                        wait,
                        Message::Text(protocol::failure(kind, message).as_ref().into()),
                    )
                    .await
                {
                    return Ended::Closed;
                }
            }
        }
    }
}

async fn banned(socket: &mut WebSocket, app: &Arc<App>, address: IpAddr, now: Instant) -> Ended {
    app.limits.ban(address, now, app.config.strike_ban);
    close(socket, app.config.write_timeout, 1008, "too fast").await;
    Ended::Closed
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, AtomicU64};
    use std::time::Instant as Clock;

    use super::*;
    use crate::room::Meta;

    fn seated(capacity: usize) -> (Seated, mpsc::Receiver<Cmd>) {
        let (commands, inbox) = mpsc::channel(capacity);
        let meta = Arc::new(Meta {
            game: "g".into(),
            code: "BCDF".into(),
            public: false,
            max: 8,
            players: AtomicU32::new(0),
            taken: AtomicU32::new(0),
            present: AtomicU32::new(0),
            messages: AtomicU64::new(0),
            sleeping_since: std::sync::atomic::AtomicI64::new(0),
            created: Clock::now(),
        });
        let (_outbox_tx, outbox) = mpsc::channel(1);
        (
            Seated {
                handle: Handle { commands, meta },
                player: 1,
                conn: 1,
                outbox,
            },
            inbox,
        )
    }

    fn send(text: &str) -> String {
        format!("{{\"t\":\"send\",\"data\":{text}}}")
    }

    #[test]
    fn a_message_that_does_not_fit_in_front_of_the_room_is_told() {
        let (seated, _inbox) = seated(1);
        assert!(matches!(judge(false, &seated, &send("1")), Verdict::Fine));
        match judge(false, &seated, &send("2")) {
            Verdict::Complain(kind, _) => assert_eq!(kind, "busy"),
            _ => panic!("a full queue is told to the sender"),
        }
    }

    #[test]
    fn a_room_that_is_gone_ends_the_socket() {
        let (seated, inbox) = seated(1);
        drop(inbox);
        assert!(matches!(
            judge(false, &seated, &send("1")),
            Verdict::End(Ended::Dropped)
        ));
    }

    #[test]
    fn links_and_mistakes_are_complaints_and_leave_ends() {
        let (seated, _inbox) = seated(4);
        assert!(matches!(
            judge(false, &seated, &send("\"http://x\"")),
            Verdict::Complain("link", _)
        ));
        assert!(matches!(
            judge(true, &seated, &send("\"http://x\"")),
            Verdict::Fine
        ));
        assert!(matches!(
            judge(false, &seated, "nonsense"),
            Verdict::Complain("bad_message", _)
        ));
        assert!(matches!(
            judge(false, &seated, "{\"t\":\"leave\"}"),
            Verdict::End(Ended::Left)
        ));
    }

    fn pace() -> (Pace, Clock) {
        let now = Clock::now();
        (Pace::new(10, 10_000, 1024, now), now)
    }

    #[test]
    fn going_over_the_rate_is_slowed_and_only_a_flood_counts_as_a_strike() {
        let (mut pace, now) = pace();
        let passes: Vec<Pass> = (0..30).map(|_| pace.allows(10, now)).collect();
        assert!(passes[..20].iter().all(|pass| *pass == Pass::Fine));
        assert!(passes[20..].iter().all(|pass| *pass == Pass::Slowed));
        let flood: Vec<Pass> = (0..300).map(|_| pace.allows(10, now)).collect();
        assert!(flood.contains(&Pass::Flood));
    }

    #[test]
    fn strikes_start_again_after_a_quiet_time() {
        let (mut pace, now) = pace();
        for _ in 0..19 {
            assert!(!pace.strike(now));
        }
        assert!(
            !pace.strike(now + Duration::from_secs(6)),
            "twenty strikes with a pause are not a ban"
        );
        let mut late = now + Duration::from_secs(6);
        let mut banned = false;
        for _ in 0..25 {
            banned = pace.strike(late);
            late += Duration::from_millis(10);
        }
        assert!(banned, "twenty quick ones are");
    }

    #[test]
    fn notices_are_given_once_a_second() {
        let (mut pace, now) = pace();
        assert!(pace.notice_due(now));
        assert!(!pace.notice_due(now + Duration::from_millis(500)));
        assert!(pace.notice_due(now + Duration::from_millis(1500)));
    }
}
