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

const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const PING_EVERY: Duration = Duration::from_secs(20);
const SILENCE: Duration = Duration::from_secs(50);
const STRIKES: u32 = 20;

enum Ended {
    Closed,
    Left,
    Dropped,
}

async fn write(socket: &mut WebSocket, message: Message) -> bool {
    matches!(
        timeout(WRITE_TIMEOUT, socket.send(message)).await,
        Ok(Ok(()))
    )
}

async fn close(socket: &mut WebSocket, code: u16, reason: &str) {
    let frame = CloseFrame {
        code,
        reason: reason.to_string().into(),
    };
    _ = timeout(WRITE_TIMEOUT, socket.send(Message::Close(Some(frame)))).await;
}

async fn refuse(socket: &mut WebSocket, kind: &str, message: &str) {
    write(
        socket,
        Message::Text(protocol::failure(kind, message).as_ref().into()),
    )
    .await;
    close(socket, 1008, kind).await;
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
        let slot = app.limits.room(address, Instant::now());
        let created = slot
            .map_err(|_| ())
            .and_then(|slot| app.hub.create(game, public, max, slot).map_err(|_| ()));
        return if let Ok(created) = created {
            app.stats.rooms_created.fetch_add(1, Ordering::Relaxed);
            Some(created)
        } else {
            refuse(socket, "busy", "no more rooms can be made now").await;
            None
        };
    };
    room_by_code(socket, app, address, game, &text, "no such room").await
}

async fn room_by_code(
    socket: &mut WebSocket,
    app: &Arc<App>,
    address: IpAddr,
    game: &str,
    text: &str,
    message: &str,
) -> Option<Handle> {
    let found = crate::codes::parse(text).and_then(|code| app.hub.find(&code, game));
    if found.is_none() {
        app.limits.fail(address, Instant::now());
        refuse(socket, "no_room", message).await;
    }
    found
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
        refuse(socket, "no_game", "no such game").await;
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
        refuse(socket, "busy", "the room does not answer").await;
        return None;
    }
    let answer = timeout(Duration::from_secs(3), reply_rx).await;
    let Ok(Ok(Ok(player))) = answer else {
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
        refuse(socket, kind, message).await;
        return None;
    };
    app.stats.joins.fetch_add(1, Ordering::Relaxed);
    Some(Seated {
        handle,
        player,
        conn: conn_id,
        outbox,
    })
}

pub(crate) async fn run(mut socket: WebSocket, app: Arc<App>, address: IpAddr) {
    let request = match timeout(
        app.config.join_timeout,
        first_request(&mut socket, app.config.pre_join_max),
    )
    .await
    {
        Ok(Ok(request)) => request,
        Ok(Err(("closed", _))) => return,
        Ok(Err((kind, message))) => {
            app.limits.fail(address, Instant::now());
            refuse(&mut socket, kind, message).await;
            return;
        }
        Err(_) => {
            refuse(&mut socket, "too_slow", "no first message").await;
            return;
        }
    };
    let Some(mut seated) = seat(&mut socket, &app, address, request).await else {
        return;
    };
    let ended = talk(&mut socket, &app, address, &mut seated).await;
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
            close(&mut socket, 1000, "left").await;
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
        Ended::Dropped => close(&mut socket, 1013, "dropped").await,
    }
}

fn amount(length: usize) -> f64 {
    f64::from(u32::try_from(length).unwrap_or(u32::MAX))
}

struct Pace {
    messages: Bucket,
    bytes: Bucket,
    strikes: u32,
    last_strike: Instant,
    last_notice: Option<Instant>,
}

impl Pace {
    fn new(app: &App, now: Instant) -> Self {
        let rate = f64::from(app.config.rate);
        let byte_rate = f64::from(app.config.bytes_per_second);
        Self {
            messages: Bucket::new(rate, rate * 2.0, now),
            bytes: Bucket::new(
                byte_rate,
                (byte_rate * 4.0).max(amount(app.config.max_message)),
                now,
            ),
            strikes: 0,
            last_strike: now,
            last_notice: None,
        }
    }

    fn allows(&mut self, length: usize, now: Instant) -> bool {
        let fits = self.messages.take(now) && self.bytes.take_many(amount(length), now);
        if fits && now.duration_since(self.last_strike) > Duration::from_secs(5) {
            self.strikes = 0;
        }
        fits
    }

    fn strike(&mut self, now: Instant) -> bool {
        self.strikes += 1;
        self.last_strike = now;
        self.strikes >= STRIKES
    }

    fn notice_due(&mut self, now: Instant) -> bool {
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
    Complain(&'static str, &'static str),
    End(Ended),
}

fn judge(app: &App, seated: &Seated, text: &str) -> Verdict {
    match protocol::parse(text) {
        Ok(Request::Leave) => Verdict::End(Ended::Left),
        Ok(Request::Send { to, data }) => {
            let linked =
                serde_json::from_str::<Value>(data.get()).map(|value| protocol::has_link(&value));
            match linked {
                Err(_) => Verdict::Complain("bad_message", "the data is not valid"),
                Ok(true) if !app.config.allow_links => {
                    Verdict::Complain("link", "links are not passed on")
                }
                Ok(_) => {
                    let command = Cmd::Send {
                        player: seated.player,
                        conn: seated.conn,
                        to,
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
    let mut pace = Pace::new(app, started);
    let mut last_heard = started;
    let mut ticker = interval(PING_EVERY);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            outgoing = seated.outbox.recv() => {
                let Some(text) = outgoing else { return Ended::Dropped };
                if !write(socket, Message::Text(text.as_ref().into())).await {
                    return Ended::Closed;
                }
            }
            _ = ticker.tick() => {
                if last_heard.elapsed() > SILENCE || !write(socket, Message::Ping(Vec::new().into())).await {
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
                        close(socket, 1003, "text only").await;
                        return Ended::Closed;
                    }
                    Message::Close(_) => return Ended::Closed,
                };
                let now = Instant::now();
                let (kind, message) = if pace.allows(text.len(), now) {
                    match judge(app, seated, &text) {
                        Verdict::Fine => continue,
                        Verdict::End(ended) => return ended,
                        Verdict::Complain(kind, message) => (kind, message),
                    }
                } else {
                    ("rate", "too many messages")
                };
                if pace.strike(now) {
                    app.limits.ban(address, now);
                    close(socket, 1008, "too fast").await;
                    return Ended::Closed;
                }
                if (kind != "rate" || pace.notice_due(now))
                    && !write(socket, Message::Text(protocol::failure(kind, message).as_ref().into())).await
                {
                    return Ended::Closed;
                }
            }
        }
    }
}
