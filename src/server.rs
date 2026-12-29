use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Extension;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::{JoinHandle, JoinSet};

use crate::app::{App, Held};
use crate::config::{Config, load_admin_key};
use crate::http::{self, Peer};
use crate::hub::{Hub, Stats};
use crate::limits::{LimitConfig, Limits};
use crate::log;
use crate::room::Settings;
use crate::store::Store;
use crate::util::unix_now;

static REFUSED_HINT: log::Throttle = log::Throttle::new();

pub struct Running {
    address: SocketAddr,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
    admin_key: String,
    admin_key_path: PathBuf,
    _lock: std::fs::File,
}

impl Running {
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn admin_key(&self) -> &str {
        &self.admin_key
    }

    pub fn admin_key_path(&self) -> &std::path::Path {
        &self.admin_key_path
    }

    pub async fn stop(self) {
        _ = self.stop.send(true);
        _ = tokio::time::timeout(Duration::from_secs(5), self.task).await;
    }

    pub async fn finished(&mut self) {
        _ = (&mut self.task).await;
    }
}

pub async fn start(config: Config) -> Result<Running, String> {
    config.validate()?;
    crate::store::data_dir_ready(&config.data)?;
    let lock = match crate::store::lock_data(&config.data) {
        Ok(lock) => lock,
        Err(crate::store::LockError::Busy) => {
            return Err(format!(
                "another lobbybox already uses {}",
                config.data.display()
            ));
        }
        Err(crate::store::LockError::Failed(why)) => return Err(why),
    };
    let store = Store::open(&config.data)?;
    let (admin_key, admin_key_path) = load_admin_key(&config.data)?;
    let listener = TcpListener::bind(config.listen)
        .await
        .map_err(|error| format!("cannot listen on {}: {error}", config.listen))?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    let limits = Limits::new(LimitConfig {
        per_address: config.per_address,
        joins_per_minute: config.joins_per_minute,
        failures_per_minute: config.failures_per_minute,
        scores_per_minute: config.scores_per_minute,
        block: Duration::from_secs(60),
        addresses: 100_000,
        rooms_per_address: config.rooms_per_address,
    });
    let hub = Hub::new(
        Settings {
            hold: config.hold,
            sleep: config.sleep,
            max_message: config.max_message,
            free_names: config.free_names,
            room_rate: f64::from(config.room_rate),
            inbox: config.room_inbox,
        },
        config.max_rooms,
        config.max_sleeping,
    );
    let keep: Vec<(String, u32)> = config
        .games
        .iter()
        .map(|(game, rules)| (game.clone(), rules.keep_days))
        .collect();
    let app = Arc::new(App {
        config,
        hub,
        store,
        limits,
        stats: Stats::default(),
        admin_key: admin_key.clone(),
        started: Instant::now(),
        next_conn: AtomicU64::new(1),
    });
    let (stop, stopped) = watch::channel(false);
    let maintenance = tokio::spawn(maintain(Arc::clone(&app), keep, stopped.clone()));
    let task = tokio::spawn(accept_loop(listener, app, stopped, maintenance));
    Ok(Running {
        address,
        stop,
        task,
        admin_key,
        admin_key_path,
        _lock: lock,
    })
}

async fn maintain(app: Arc<App>, keep: Vec<(String, u32)>, mut stopped: watch::Receiver<bool>) {
    let mut ticks = 0_u32;
    let mut every = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            _ = every.tick() => {}
            _ = stopped.changed() => return,
        }
        app.limits.sweep(Instant::now());
        if ticks.is_multiple_of(120) {
            match app.store.prune(keep.clone(), unix_now()).await {
                Ok(0) => {}
                Ok(removed) => log::event("pruned old scores", &[("count", &removed.to_string())]),
                Err(_) => log::event("pruning failed", &[]),
            }
        }
        ticks = ticks.wrapping_add(1);
    }
}

fn turn_away(stream: &TcpStream, retry_after: u64) {
    let text = format!(
        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: {retry_after}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    _ = stream.try_write(text.as_bytes());
}

async fn accept_loop(
    listener: TcpListener,
    app: Arc<App>,
    mut stopped: watch::Receiver<bool>,
    maintenance: JoinHandle<()>,
) {
    let permits = Arc::new(Semaphore::new(app.config.max_connections));
    let router = http::router(Arc::clone(&app));
    let mut tasks = JoinSet::new();
    let mut watch = OneAddress::default();
    loop {
        tokio::select! {
            _ = stopped.changed() => break,
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            accepted = listener.accept() => {
                let Ok((stream, peer)) = accepted else {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                };
                let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                    app.stats.refused.fetch_add(1, Ordering::Relaxed);
                    turn_away(&stream, 5);
                    continue;
                };
                if watch.see(peer.ip(), app.config.trust_proxy.is_empty()) {
                    log::event(
                        "nearly every connection comes from one address: when a proxy is in front, name it with --trust-proxy, or every player shares one set of limits",
                        &[],
                    );
                }
                let guard = if app.config.trusts(peer.ip()) {
                    None
                } else {
                    match app.limits.open(peer.ip(), Instant::now()) {
                        Ok(guard) => Some(guard),
                        Err(denied) => {
                            app.stats.refused.fetch_add(1, Ordering::Relaxed);
                            if app.config.trust_proxy.is_empty() && REFUSED_HINT.allow() {
                                log::event("a player was refused: when a proxy is in front, name it with --trust-proxy, or every player shares one set of limits", &[]);
                            }
                            turn_away(&stream, denied.retry_after);
                            continue;
                        }
                    }
                };
                if stream.set_nodelay(true).is_ok() && stream.nodelay().unwrap_or(false) {
                    app.stats.tuned.fetch_add(1, Ordering::Relaxed);
                }
                app.stats.connections.fetch_add(1, Ordering::Relaxed);
                let held = Held::new(permit, guard);
                let service = TowerToHyperService::new(
                    router.clone().layer(Extension(Peer { ip: peer.ip(), held: Arc::clone(&held) })),
                );
                tasks.spawn(async move {
                    let _held = held;
                    let connection = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(5))
                        .max_buf_size(16 * 1024)
                        .serve_connection(TokioIo::new(stream), service)
                        .with_upgrades();
                    _ = connection.await;
                });
            }
        }
    }
    tasks.abort_all();
    maintenance.abort();
}

#[derive(Default)]
struct OneAddress {
    seen: u32,
    counts: std::collections::HashMap<IpAddr, u32>,
}

impl OneAddress {
    const SAMPLE: u32 = 200;

    fn see(&mut self, address: IpAddr, nobody_trusted: bool) -> bool {
        if !nobody_trusted || self.seen >= Self::SAMPLE {
            return false;
        }
        self.seen += 1;
        *self.counts.entry(address).or_default() += 1;
        if self.seen < Self::SAMPLE {
            return false;
        }
        let top = self.counts.values().copied().max().unwrap_or(0);
        self.counts.clear();
        top * 100 >= Self::SAMPLE * 95
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(last: u8) -> IpAddr {
        IpAddr::from([10, 0, 0, last])
    }

    #[test]
    fn says_so_once_when_nearly_everything_comes_from_one_address() {
        let mut watch = OneAddress::default();
        let said: Vec<bool> = (0..300).map(|_| watch.see(ip(1), true)).collect();
        assert_eq!(said.iter().filter(|said| **said).count(), 1);
        assert!(said[199]);
    }

    #[test]
    fn stays_quiet_for_many_addresses_and_when_a_proxy_is_named() {
        let mut watch = OneAddress::default();
        assert!(
            !(0..300_u32).any(|number| watch.see(ip(u8::try_from(number % 50).unwrap()), true))
        );
        let mut named = OneAddress::default();
        assert!(!(0..300).any(|_| named.see(ip(1), false)));
    }
}
