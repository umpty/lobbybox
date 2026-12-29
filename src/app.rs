use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Instant;

use axum::http::HeaderMap;

use crate::config::Config;
use crate::hub::{Hub, Stats};
use crate::limits::Limits;
use crate::store::Store;

pub(crate) struct App {
    pub(crate) config: Config,
    pub(crate) hub: Arc<Hub>,
    pub(crate) store: Store,
    pub(crate) limits: Arc<Limits>,
    pub(crate) stats: Stats,
    pub(crate) admin_key: String,
    pub(crate) started: Instant,
    pub(crate) next_conn: AtomicU64,
}

pub(crate) fn client_address(app: &App, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    if !app.config.behind_proxy {
        return peer;
    }
    headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit(',').next())
        .and_then(|last| last.trim().parse().ok())
        .unwrap_or(peer)
}

pub(crate) struct Held {
    _permit: tokio::sync::OwnedSemaphorePermit,
    _guard: Option<crate::limits::Guard>,
}

impl Held {
    pub(crate) fn new(
        permit: tokio::sync::OwnedSemaphorePermit,
        guard: Option<crate::limits::Guard>,
    ) -> Arc<Self> {
        Arc::new(Self {
            _permit: permit,
            _guard: guard,
        })
    }
}
