use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use lobbybox::{Config, Rules, Running};
use serde_json::{Value, json};
use tokio::net::TcpStream as AsyncStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub(crate) const ORIGIN: &str = "http://game.test";
static COUNTER: AtomicU32 = AtomicU32::new(0);

pub(crate) struct Server {
    pub running: Running,
    pub dir: PathBuf,
}

impl Server {
    pub(crate) async fn start() -> Self {
        Self::with(|_| {}).await
    }

    pub(crate) async fn with(tweak: impl FnOnce(&mut Config)) -> Self {
        Self::in_dir(temp_dir("server"), tweak).await
    }

    pub(crate) async fn in_dir(dir: PathBuf, tweak: impl FnOnce(&mut Config)) -> Self {
        let games = BTreeMap::from([
            ("snake".to_string(), Rules::default()),
            ("pong".to_string(), Rules::default()),
        ]);
        let mut config = Config::new(dir.clone(), games, vec![ORIGIN.to_string()]);
        config.listen = SocketAddr::from(([127, 0, 0, 1], 0));
        config.joins_per_minute = 6000;
        config.scores_per_minute = 6000;
        config.rate = 1000;
        tweak(&mut config);
        let running = lobbybox::start(config).await.expect("the server starts");
        Self { running, dir }
    }

    pub(crate) fn addr(&self) -> SocketAddr {
        self.running.address()
    }

    pub(crate) async fn connect(&self) -> Client {
        self.connect_as(Some(ORIGIN)).await.expect("connects")
    }

    pub(crate) async fn connect_as(&self, origin: Option<&str>) -> Result<Client, String> {
        let mut request = format!("ws://{}/v1/ws", self.addr())
            .into_client_request()
            .expect("request");
        if let Some(origin) = origin {
            request
                .headers_mut()
                .insert("origin", origin.parse().expect("header"));
        }
        match tokio_tungstenite::connect_async(request).await {
            Ok((socket, _)) => Ok(Client { socket }),
            Err(error) => Err(error.to_string()),
        }
    }

    pub(crate) async fn stop_keeping_data(self) -> PathBuf {
        let dir = self.dir.clone();
        self.running.stop().await;
        dir
    }

    pub(crate) async fn stop(self) {
        let dir = self.dir.clone();
        self.running.stop().await;
        _ = std::fs::remove_dir_all(dir);
    }
}

pub(crate) fn temp_dir(label: &str) -> PathBuf {
    let number = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "lobbybox-test-{label}-{}-{number}",
        std::process::id()
    ));
    _ = std::fs::remove_dir_all(&dir);
    dir
}

pub(crate) struct Client {
    pub socket: WebSocketStream<MaybeTlsStream<AsyncStream>>,
}

impl Client {
    pub(crate) async fn send(&mut self, value: Value) {
        self.socket
            .send(Message::Text(value.to_string().into()))
            .await
            .expect("send");
    }

    pub(crate) async fn try_send(&mut self, value: Value) -> bool {
        self.socket
            .send(Message::Text(value.to_string().into()))
            .await
            .is_ok()
    }

    pub(crate) async fn send_text(&mut self, text: &str) {
        self.socket
            .send(Message::Text(text.to_string().into()))
            .await
            .expect("send");
    }

    pub(crate) async fn next(&mut self) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let message = tokio::time::timeout_at(deadline, self.socket.next())
                .await
                .expect("a message arrives in time")
                .expect("the socket is open")
                .expect("no error");
            if let Message::Text(text) = message {
                return serde_json::from_str(&text).expect("json");
            }
        }
    }

    pub(crate) async fn next_of(&mut self, kind: &str) -> Value {
        for _ in 0..50 {
            let value = self.next().await;
            if value["t"] == kind {
                return value;
            }
        }
        panic!("no message of kind {kind}");
    }

    pub(crate) async fn closed(&mut self) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match tokio::time::timeout_at(deadline, self.socket.next()).await {
                Err(_) => return false,
                Ok(None | Some(Err(_) | Ok(Message::Close(_)))) => return true,
                Ok(Some(Ok(_))) => {}
            }
        }
    }

    pub(crate) async fn join(&mut self, game: &str, extra: Value) -> Value {
        let mut message = json!({"t": "join", "game": game});
        for (key, value) in extra.as_object().expect("object") {
            message[key] = value.clone();
        }
        self.send(message).await;
        self.next().await
    }

    pub(crate) fn drop_connection(self) {
        drop(self.socket);
    }
}

pub(crate) struct Answer {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl Answer {
    pub(crate) fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("json body: {:?}", self.body))
    }
}

pub(crate) fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Answer {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (name, value) in headers {
        write!(request, "{name}: {value}\r\n").expect("string");
    }
    if !body.is_empty() {
        write!(request, "Content-Length: {}\r\n", body.len()).expect("string");
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).expect("write");
    let mut raw = Vec::new();
    _ = stream.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let headers: BTreeMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let body = if headers
        .get("transfer-encoding")
        .is_some_and(|value: &String| value.contains("chunked"))
    {
        unchunk(body)
    } else {
        body.to_string()
    };
    Answer {
        status,
        headers,
        body,
    }
}

fn unchunk(body: &str) -> String {
    let mut rest = body;
    let mut out = String::new();
    while let Some((size, after)) = rest.split_once("\r\n") {
        let Ok(length) = usize::from_str_radix(size.trim(), 16) else {
            break;
        };
        if length == 0 || after.len() < length {
            break;
        }
        out.push_str(&after[..length]);
        rest = after[length..].trim_start_matches("\r\n");
    }
    out
}

pub(crate) async fn http_async(
    addr: SocketAddr,
    method: &'static str,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
) -> Answer {
    tokio::task::spawn_blocking(move || {
        let pairs: Vec<(&str, &str)> = headers
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        http(addr, method, &path, &pairs, &body)
    })
    .await
    .expect("task")
}

pub(crate) async fn get(server: &Server, path: &str) -> Answer {
    http_async(
        server.addr(),
        "GET",
        path.to_string(),
        vec![("Origin".into(), ORIGIN.into())],
        String::new(),
    )
    .await
}

pub(crate) async fn post_score(server: &Server, game: &str, name: &str, value: Value) -> Answer {
    post_raw(
        server,
        game,
        &json!({"name": name, "value": value}).to_string(),
    )
    .await
}

pub(crate) async fn post_raw(server: &Server, game: &str, body: &str) -> Answer {
    http_async(
        server.addr(),
        "POST",
        format!("/v1/games/{game}/scores"),
        vec![
            ("Origin".into(), ORIGIN.into()),
            ("Content-Type".into(), "application/json".into()),
        ],
        body.to_string(),
    )
    .await
}

pub(crate) async fn admin(
    server: &Server,
    method: &'static str,
    path: &str,
    key: Option<&str>,
) -> Answer {
    let headers =
        key.map_or_default(|key| vec![("Authorization".to_string(), format!("Bearer {key}"))]);
    http_async(
        server.addr(),
        method,
        path.to_string(),
        headers,
        String::new(),
    )
    .await
}

pub(crate) async fn two_players(
    server: &Server,
    game: &str,
) -> (Client, Value, Client, Value, String) {
    let mut first = server.connect().await;
    let one = first.join(game, json!({})).await;
    let code = one["code"].as_str().expect("code").to_string();
    let mut second = server.connect().await;
    let two = second.join(game, json!({"code": code})).await;
    first.next_of("join").await;
    (first, one, second, two, code)
}

pub(crate) async fn within<T>(what: &str, work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .unwrap_or_else(|_| panic!("{what} did not happen within 10 seconds"))
}
