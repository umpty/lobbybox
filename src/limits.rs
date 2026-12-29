use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub(crate) struct Bucket {
    tokens: f64,
    rate: f64,
    burst: f64,
    last: Instant,
}

impl Bucket {
    pub(crate) fn new(rate: f64, burst: f64, now: Instant) -> Self {
        Self {
            tokens: burst,
            rate,
            burst,
            last: now,
        }
    }

    pub(crate) fn take(&mut self, now: Instant) -> bool {
        self.take_many(1.0, now)
    }

    pub(crate) fn take_many(&mut self, amount: f64, now: Instant) -> bool {
        let passed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + passed * self.rate).min(self.burst);
        if self.tokens >= amount {
            self.tokens -= amount;
            true
        } else {
            false
        }
    }

    fn full(&self, now: Instant) -> bool {
        let passed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens + passed * self.rate >= self.burst
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LimitConfig {
    pub(crate) per_address: u32,
    pub(crate) joins_per_minute: u32,
    pub(crate) failures_per_minute: u32,
    pub(crate) scores_per_minute: u32,
    pub(crate) block: Duration,
    pub(crate) addresses: usize,
    pub(crate) rooms_per_address: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Denied {
    pub(crate) retry_after: u64,
}

struct State {
    connections: u32,
    rooms: u32,
    joins: Bucket,
    scores: Bucket,
    failures: u32,
    window: Instant,
    blocked_until: Option<Instant>,
    touched: Instant,
}

pub(crate) struct Limits {
    config: LimitConfig,
    map: Mutex<HashMap<IpAddr, State>>,
}

pub(crate) struct RoomSlot {
    limits: Arc<Limits>,
    key: IpAddr,
}

impl Drop for RoomSlot {
    fn drop(&mut self) {
        let mut map = self.limits.lock();
        if let Some(state) = map.get_mut(&self.key) {
            state.rooms = state.rooms.saturating_sub(1);
        }
    }
}

pub(crate) struct Guard {
    limits: Arc<Limits>,
    key: IpAddr,
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut map = self.limits.lock();
        if let Some(state) = map.get_mut(&self.key) {
            state.connections = state.connections.saturating_sub(1);
        }
    }
}

pub(crate) fn key(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                IpAddr::V4(v4)
            } else {
                let mut segments = v6.segments();
                segments[4..].fill(0);
                IpAddr::V6(Ipv6Addr::from(segments))
            }
        }
    }
}

impl Limits {
    pub(crate) fn new(config: LimitConfig) -> Arc<Self> {
        Arc::new(Self {
            config,
            map: Mutex::new(HashMap::new()),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<IpAddr, State>> {
        self.map.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn state<'a>(
        &self,
        map: &'a mut HashMap<IpAddr, State>,
        key: IpAddr,
        now: Instant,
    ) -> Option<&'a mut State> {
        if !map.contains_key(&key) {
            if map.len() >= self.config.addresses {
                return None;
            }
            let per_minute = |n: u32| (f64::from(n) / 60.0, f64::from(n.max(1)));
            let (join_rate, join_burst) = per_minute(self.config.joins_per_minute);
            let (score_rate, score_burst) = per_minute(self.config.scores_per_minute);
            map.insert(
                key,
                State {
                    connections: 0,
                    rooms: 0,
                    joins: Bucket::new(join_rate, join_burst, now),
                    scores: Bucket::new(score_rate, score_burst, now),
                    failures: 0,
                    window: now,
                    blocked_until: None,
                    touched: now,
                },
            );
        }
        let state = map.get_mut(&key)?;
        state.touched = now;
        Some(state)
    }

    pub(crate) fn open(self: &Arc<Self>, address: IpAddr, now: Instant) -> Result<Guard, Denied> {
        let key = key(address);
        let mut map = self.lock();
        let state = self
            .state(&mut map, key, now)
            .ok_or(Denied { retry_after: 30 })?;
        Self::blocked(state, now)?;
        if state.connections >= self.config.per_address {
            return Err(Denied { retry_after: 5 });
        }
        state.connections += 1;
        Ok(Guard {
            limits: Arc::clone(self),
            key,
        })
    }

    fn blocked(state: &mut State, now: Instant) -> Result<(), Denied> {
        match state.blocked_until {
            Some(until) if until > now => Err(Denied {
                retry_after: (until - now).as_secs() + 1,
            }),
            Some(_) => {
                state.blocked_until = None;
                state.failures = 0;
                Ok(())
            }
            None => Ok(()),
        }
    }

    pub(crate) fn join(&self, address: IpAddr, now: Instant) -> Result<(), Denied> {
        let mut map = self.lock();
        let state = self
            .state(&mut map, key(address), now)
            .ok_or(Denied { retry_after: 30 })?;
        Self::blocked(state, now)?;
        if state.joins.take(now) {
            Ok(())
        } else {
            Err(Denied { retry_after: 5 })
        }
    }

    pub(crate) fn check_blocked(&self, address: IpAddr, now: Instant) -> Result<(), Denied> {
        let mut map = self.lock();
        let state = self
            .state(&mut map, key(address), now)
            .ok_or(Denied { retry_after: 30 })?;
        Self::blocked(state, now)
    }

    pub(crate) fn fail(&self, address: IpAddr, now: Instant) {
        let mut map = self.lock();
        let Some(state) = self.state(&mut map, key(address), now) else {
            return;
        };
        if now.saturating_duration_since(state.window) > Duration::from_secs(60) {
            state.window = now;
            state.failures = 0;
        }
        state.failures += 1;
        if state.failures >= self.config.failures_per_minute {
            state.blocked_until = Some(now + self.config.block);
        }
    }

    pub(crate) fn room(
        self: &Arc<Self>,
        address: IpAddr,
        now: Instant,
    ) -> Result<RoomSlot, Denied> {
        let key = key(address);
        let mut map = self.lock();
        let state = self
            .state(&mut map, key, now)
            .ok_or(Denied { retry_after: 30 })?;
        if state.rooms >= self.config.rooms_per_address {
            return Err(Denied { retry_after: 30 });
        }
        state.rooms += 1;
        Ok(RoomSlot {
            limits: Arc::clone(self),
            key,
        })
    }

    pub(crate) fn ban(&self, address: IpAddr, now: Instant, duration: Duration) {
        let mut map = self.lock();
        if let Some(state) = self.state(&mut map, key(address), now) {
            let until = now + duration;
            state.blocked_until = Some(state.blocked_until.map_or(until, |old| old.max(until)));
        }
    }

    pub(crate) fn score(&self, address: IpAddr, now: Instant) -> Result<(), Denied> {
        let mut map = self.lock();
        let state = self
            .state(&mut map, key(address), now)
            .ok_or(Denied { retry_after: 30 })?;
        if state.scores.take(now) {
            Ok(())
        } else {
            Err(Denied { retry_after: 10 })
        }
    }

    pub(crate) fn sweep(&self, now: Instant) {
        let mut map = self.lock();
        map.retain(|_, state| {
            state.connections > 0
                || state.blocked_until.is_some_and(|until| until > now)
                || now.saturating_duration_since(state.touched) < Duration::from_secs(120)
                || state.rooms > 0
                || !(state.joins.full(now) && state.scores.full(now))
        });
    }

    pub(crate) fn known(&self) -> usize {
        self.lock().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> LimitConfig {
        LimitConfig {
            per_address: 2,
            joins_per_minute: 3,
            failures_per_minute: 3,
            scores_per_minute: 2,
            block: Duration::from_secs(60),
            addresses: 3,
            rooms_per_address: 2,
        }
    }

    fn ip(last: u8) -> IpAddr {
        IpAddr::from([10, 0, 0, last])
    }

    #[test]
    fn bucket_refills_over_time() {
        let start = Instant::now();
        let mut bucket = Bucket::new(1.0, 2.0, start);
        assert!(bucket.take(start) && bucket.take(start));
        assert!(!bucket.take(start));
        assert!(bucket.take(start + Duration::from_millis(1100)));
        assert!(!bucket.take(start + Duration::from_millis(1200)));
    }

    #[test]
    fn bucket_takes_amounts_and_refuses_what_is_not_there() {
        let start = Instant::now();
        let mut bucket = Bucket::new(100.0, 300.0, start);
        assert!(bucket.take_many(200.0, start));
        assert!(!bucket.take_many(200.0, start));
        assert!(bucket.take_many(100.0, start));
        assert!(bucket.take_many(200.0, start + Duration::from_secs(2)));
        assert!(!bucket.take_many(301.0, start + Duration::from_secs(60)));
    }

    #[test]
    fn caps_open_connections_per_address_and_frees_them() {
        let limits = Limits::new(config());
        let now = Instant::now();
        let first = limits.open(ip(1), now).unwrap();
        let _second = limits.open(ip(1), now).unwrap();
        assert!(limits.open(ip(1), now).is_err());
        assert!(limits.open(ip(2), now).is_ok());
        drop(first);
        assert!(limits.open(ip(1), now).is_ok());
    }

    #[test]
    fn blocks_an_address_after_many_failures_and_releases_it() {
        let limits = Limits::new(config());
        let now = Instant::now();
        for _ in 0..3 {
            limits.fail(ip(1), now);
        }
        let denied = limits.join(ip(1), now).unwrap_err();
        assert!(denied.retry_after >= 59);
        assert!(limits.join(ip(2), now).is_ok());
        assert!(limits.join(ip(1), now + Duration::from_secs(61)).is_ok());
    }

    #[test]
    fn caps_the_rooms_one_address_holds_and_frees_them() {
        let limits = Limits::new(config());
        let now = Instant::now();
        let first = limits.room(ip(1), now).unwrap();
        let _second = limits.room(ip(1), now).unwrap();
        assert!(limits.room(ip(1), now).is_err());
        assert!(limits.room(ip(2), now).is_ok());
        drop(first);
        assert!(limits.room(ip(1), now).is_ok());
        limits.sweep(now + Duration::from_secs(500));
        assert_eq!(limits.known(), 1);
    }

    #[test]
    fn a_banned_address_cannot_connect_until_the_ban_ends() {
        let limits = Limits::new(config());
        let now = Instant::now();
        limits.ban(ip(1), now, Duration::from_secs(60));
        assert!(limits.open(ip(1), now).is_err());
        assert!(limits.join(ip(1), now).is_err());
        assert!(limits.open(ip(2), now).is_ok());
        assert!(limits.open(ip(1), now + Duration::from_secs(61)).is_ok());
    }

    #[test]
    fn failures_older_than_a_minute_do_not_add_up() {
        let limits = Limits::new(config());
        let now = Instant::now();
        limits.fail(ip(1), now);
        limits.fail(ip(1), now);
        limits.fail(ip(1), now + Duration::from_secs(61));
        assert!(
            limits
                .check_blocked(ip(1), now + Duration::from_secs(62))
                .is_ok()
        );
    }

    #[test]
    fn limits_joins_and_scores() {
        let limits = Limits::new(config());
        let now = Instant::now();
        for _ in 0..3 {
            limits.join(ip(1), now).unwrap();
        }
        assert!(limits.join(ip(1), now).is_err());
        limits.score(ip(1), now).unwrap();
        limits.score(ip(1), now).unwrap();
        assert!(limits.score(ip(1), now).is_err());
    }

    #[test]
    fn refuses_new_addresses_when_the_table_is_full_and_sweeps_idle_ones() {
        let limits = Limits::new(config());
        let now = Instant::now();
        for last in 1..=3 {
            limits.join(ip(last), now).unwrap();
        }
        assert!(limits.join(ip(4), now).is_err());
        limits.sweep(now + Duration::from_secs(200));
        assert_eq!(limits.known(), 0);
        assert!(limits.join(ip(4), now + Duration::from_secs(200)).is_ok());
    }

    #[test]
    fn groups_ipv6_by_network_and_maps_ipv4() {
        let a: IpAddr = "2001:db8::1".parse().unwrap();
        let b: IpAddr = "2001:db8::ffff".parse().unwrap();
        let c: IpAddr = "2001:db8:0:1::1".parse().unwrap();
        assert_eq!(key(a), key(b));
        assert_ne!(key(a), key(c));
        let mapped: IpAddr = "::ffff:10.0.0.1".parse().unwrap();
        assert_eq!(key(mapped), ip(1));
    }

    #[test]
    fn a_busy_connection_stays_through_a_sweep() {
        let limits = Limits::new(config());
        let now = Instant::now();
        let _guard = limits.open(ip(1), now).unwrap();
        limits.sweep(now + Duration::from_secs(500));
        assert_eq!(limits.known(), 1);
    }
}
