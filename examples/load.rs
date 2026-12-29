#![forbid(unsafe_code)]

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::Message;

struct Options {
    url: String,
    origin: String,
    game: String,
    seed: u64,
    rooms: usize,
    hostile: usize,
    seconds: u64,
    source: Option<std::net::IpAddr>,
    spread: Option<u32>,
    mix: [u64; 3],
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }
}

type Socket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

fn source_for(number: u32) -> std::net::IpAddr {
    let number = number % 60_000;
    std::net::Ipv4Addr::new(
        127,
        8,
        u8::try_from(number / 250).unwrap_or(0),
        u8::try_from(number % 250 + 1).unwrap_or(1),
    )
    .into()
}

async fn connect(options: &Options, source: Option<std::net::IpAddr>) -> Option<Socket> {
    let mut request = options.url.as_str().into_client_request().ok()?;
    request
        .headers_mut()
        .insert("origin", options.origin.parse().ok()?);
    let uri = request.uri();
    let target = format!("{}:{}", uri.host()?, uri.port_u16().unwrap_or(80));
    let address = tokio::net::lookup_host(target).await.ok()?.next()?;
    let socket = tokio::net::TcpSocket::new_v4().ok()?;
    if let Some(source) = source.or(options.source) {
        socket.bind(std::net::SocketAddr::new(source, 0)).ok()?;
    }
    let stream = socket.connect(address).await.ok()?;
    stream.set_nodelay(true).ok()?;
    tokio_tungstenite::client_async(request, stream)
        .await
        .ok()
        .map(|(socket, _)| socket)
}

async fn next_json(socket: &mut Socket) -> Option<Value> {
    loop {
        match socket.next().await? {
            Ok(Message::Text(text)) => return serde_json::from_str(&text).ok(),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

async fn join(
    options: &Options,
    code: Option<&str>,
    source: Option<std::net::IpAddr>,
) -> Option<(Socket, Value)> {
    let mut socket = connect(options, source).await?;
    let mut message = json!({"t": "join", "game": options.game});
    if let Some(code) = code {
        message["code"] = json!(code);
    }
    socket
        .send(Message::Text(message.to_string().into()))
        .await
        .ok()?;
    let joined = next_json(&mut socket).await?;
    (joined["t"] == "joined").then_some((socket, joined))
}

async fn well_behaved(
    options: Arc<Options>,
    latencies: Arc<Mutex<Vec<(u64, u64)>>>,
    stop: Arc<AtomicBool>,
    lost: Arc<AtomicU64>,
    source: Option<std::net::IpAddr>,
) {
    let Some((mut one, joined)) = join(&options, None, source).await else {
        lost.fetch_add(1, Ordering::Relaxed);
        return;
    };
    let code = joined["code"].as_str().unwrap_or_default().to_string();
    let Some((mut two, _)) = join(&options, Some(&code), source).await else {
        lost.fetch_add(1, Ordering::Relaxed);
        return;
    };
    let started = Instant::now();
    let mut ticker = tokio::time::interval(Duration::from_millis(100));
    let mut sent = std::collections::HashMap::new();
    let mut number = 0_u64;
    while !stop.load(Ordering::Relaxed) {
        tokio::select! {
            _ = ticker.tick() => {
                number += 1;
                sent.insert(number, Instant::now());
                let text = json!({"t": "send", "data": {"n": number}}).to_string();
                if one.send(Message::Text(text.into())).await.is_err() {
                    lost.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            }
            message = one.next() => {
                if let Some(Ok(Message::Text(text))) = message {
                    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    if let Some(at) = value["data"]["n"].as_u64().and_then(|n| sent.remove(&n)) {
                        let micros = u64::try_from(at.elapsed().as_micros()).unwrap_or(u64::MAX);
                        if started.elapsed() > Duration::from_secs(1) {
                            latencies.lock().await.push((started.elapsed().as_secs(), micros));
                        }
                    }
                } else if message.is_none() {
                    lost.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            }
            _ = two.next() => {}
        }
    }
}

async fn never_reads(
    options: Arc<Options>,
    stop: Arc<AtomicBool>,
    source: Option<std::net::IpAddr>,
) {
    let pad = "x".repeat(8000);
    while !stop.load(Ordering::Relaxed) {
        let Some((mut socket, _)) = join(&options, None, source).await else {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        while !stop.load(Ordering::Relaxed) {
            let text = json!({"t": "send", "data": {"pad": pad}}).to_string();
            let sent = tokio::time::timeout(
                Duration::from_secs(1),
                socket.send(Message::Text(text.into())),
            )
            .await;
            if !matches!(sent, Ok(Ok(()))) {
                break;
            }
        }
    }
}

async fn liar(
    options: Arc<Options>,
    stop: Arc<AtomicBool>,
    seed: u64,
    source: Option<std::net::IpAddr>,
) {
    let mut random = Random(seed | 1);
    while !stop.load(Ordering::Relaxed) {
        let Some(mut socket) = connect(&options, source).await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        for _ in 0..20 {
            let text = match random.below(5) {
                0 => "not json at all".to_string(),
                1 => json!({"t": "back", "game": options.game, "code": "BCDF", "secret": "00"})
                    .to_string(),
                2 => json!({"t": "join", "game": options.game, "code": "ZZZZ"}).to_string(),
                3 => format!(
                    "{{\"t\":\"send\",\"data\":\"{}\"}}",
                    "y".repeat(usize::try_from(random.below(40_000)).unwrap_or(0))
                ),
                _ => json!({"t": "join", "game": "nonesuch"}).to_string(),
            };
            if socket.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn vanishes(
    options: Arc<Options>,
    stop: Arc<AtomicBool>,
    seed: u64,
    source: Option<std::net::IpAddr>,
) {
    let mut random = Random(seed | 1);
    while !stop.load(Ordering::Relaxed) {
        if let Some((socket, _)) = join(&options, None, source).await {
            tokio::time::sleep(Duration::from_millis(random.below(200))).await;
            drop(socket);
        }
        tokio::time::sleep(Duration::from_millis(100 + random.below(400))).await;
    }
}

fn parse(arguments: &[String]) -> Result<Options, String> {
    let mut options = Options {
        url: "ws://127.0.0.1:7878/v1/ws".into(),
        origin: "http://game.test".into(),
        game: "snake".into(),
        seed: 1,
        rooms: 20,
        hostile: 100,
        seconds: 15,
        source: None,
        spread: None,
        mix: [7, 2, 1],
    };
    let mut iterator = arguments.iter();
    while let Some(name) = iterator.next() {
        let value = iterator
            .next()
            .ok_or_else(|| format!("{name} needs a value"))?;
        let number = || {
            value
                .parse::<u64>()
                .map_err(|_| format!("{name} needs a number"))
        };
        match name.as_str() {
            "--url" => options.url.clone_from(value),
            "--origin" => options.origin.clone_from(value),
            "--game" => options.game.clone_from(value),
            "--seed" => options.seed = number()?,
            "--rooms" => options.rooms = usize::try_from(number()?).map_err(|_| "too large")?,
            "--hostile" => options.hostile = usize::try_from(number()?).map_err(|_| "too large")?,
            "--seconds" => options.seconds = number()?,
            "--spread-from" => {
                options.spread = Some(number()?.try_into().map_err(|_| "too large")?);
            }
            "--source" => {
                options.source = Some(value.parse().map_err(|_| "--source needs an address")?);
            }
            "--mix" => {
                let parts: Vec<u64> = value
                    .split(',')
                    .filter_map(|part| part.parse().ok())
                    .collect();
                options.mix = parts
                    .try_into()
                    .map_err(|_| "--mix needs three numbers such as 7,2,1")?;
                if options.mix.iter().sum::<u64>() == 0 {
                    return Err("--mix needs one weight above zero".into());
                }
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(options)
}

#[tokio::main]
async fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut out = std::io::stdout().lock();
    let options = match parse(&arguments) {
        Ok(options) => Arc::new(options),
        Err(message) => {
            _ = writeln!(
                std::io::stderr(),
                "load: {message}\nusage: load [--url ws://host/v1/ws] [--origin O] [--game G] [--seed N] [--rooms N] [--hostile N] [--seconds N] [--source IP] [--spread-from N] [--mix A,B,C]"
            );
            std::process::exit(2);
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    let latencies = Arc::new(Mutex::new(Vec::new()));
    let lost = Arc::new(AtomicU64::new(0));
    let mut tasks = Vec::new();
    for index in 0..options.rooms {
        let source = options
            .spread
            .map(|from| source_for(from + u32::try_from(index).unwrap_or(0)));
        tasks.push(tokio::spawn(well_behaved(
            Arc::clone(&options),
            Arc::clone(&latencies),
            Arc::clone(&stop),
            Arc::clone(&lost),
            source,
        )));
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut random = Random(options.seed | 1);
    let (mut slow, mut liars, mut vanishing) = (0, 0, 0);
    for index in 0..options.hostile {
        let seed = random.next();
        let source = options
            .spread
            .map(|from| source_for(from + u32::try_from(index).unwrap_or(0)));
        let total: u64 = options.mix.iter().sum();
        let pick = random.below(total);
        match pick {
            pick if pick < options.mix[0] => {
                slow += 1;
                tasks.push(tokio::spawn(never_reads(
                    Arc::clone(&options),
                    Arc::clone(&stop),
                    source,
                )));
            }
            pick if pick < options.mix[0] + options.mix[1] => {
                liars += 1;
                tasks.push(tokio::spawn(liar(
                    Arc::clone(&options),
                    Arc::clone(&stop),
                    seed,
                    source,
                )));
            }
            _ => {
                vanishing += 1;
                tasks.push(tokio::spawn(vanishes(
                    Arc::clone(&options),
                    Arc::clone(&stop),
                    seed,
                    source,
                )));
            }
        }
        if index % 50 == 49 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    tokio::time::sleep(Duration::from_secs(options.seconds)).await;
    stop.store(true, Ordering::Relaxed);
    for task in tasks {
        _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    }
    _ = writeln!(
        out,
        "seed {} rooms {} never-reading {} liars {} vanishing {} lost {}",
        options.seed,
        options.rooms,
        slow,
        liars,
        vanishing,
        lost.load(Ordering::Relaxed)
    );
    let samples = latencies.lock().await.clone();
    report(&mut out, "all", &samples, 0);
    report(&mut out, "after 10 s", &samples, 10);
}

fn report(out: &mut impl Write, label: &str, samples: &[(u64, u64)], from: u64) {
    let mut values: Vec<u64> = samples
        .iter()
        .filter(|(second, _)| *second >= from)
        .map(|(_, micros)| *micros)
        .collect();
    values.sort_unstable();
    let at = |share: usize| {
        values
            .get(values.len().saturating_sub(1) * share / 100)
            .copied()
            .unwrap_or(0)
    };
    let millis = |micros: u64| format!("{}.{:02}", micros / 1000, micros % 1000 / 10);
    _ = writeln!(
        out,
        "latency ms {label}: samples {} median {} p99 {} max {}",
        values.len(),
        millis(at(50)),
        millis(at(99)),
        millis(values.last().copied().unwrap_or(0))
    );
}
