use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::codes;
use crate::limits::RoomSlot;
use crate::room::{self, Cmd, Handle, Meta, Settings};

#[derive(Default)]
pub(crate) struct Stats {
    pub(crate) connections: AtomicU64,
    pub(crate) tuned: AtomicU64,
    pub(crate) rooms_created: AtomicU64,
    pub(crate) joins: AtomicU64,
    pub(crate) scores: AtomicU64,
    pub(crate) refused: AtomicU64,
    pub(crate) sockets: std::sync::atomic::AtomicI64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HubError {
    TooManyRooms,
    NoCode,
}

struct Kept {
    handle: Handle,
    owner: IpAddr,
    number: u64,
    _slot: RoomSlot,
}

fn longest_asleep(rooms: &HashMap<String, Kept>, owner: Option<IpAddr>) -> Option<String> {
    rooms
        .iter()
        .filter(|(_, kept)| owner.is_none_or(|owner| kept.owner == owner))
        .filter_map(|(code, kept)| {
            let since = kept.handle.meta.sleeping_since.load(Ordering::Relaxed);
            (since > 0).then_some(((since, kept.number), code))
        })
        .min_by_key(|(age, _)| *age)
        .map(|(_, code)| code.clone())
}

pub(crate) struct Hub {
    rooms: Mutex<HashMap<String, Kept>>,
    created: AtomicU64,
    settings: Settings,
    max_rooms: usize,
    max_sleeping: usize,
}

pub(crate) struct Listed {
    pub(crate) code: String,
    pub(crate) players: u32,
    pub(crate) max: u32,
}

impl Hub {
    pub(crate) fn new(settings: Settings, max_rooms: usize, max_sleeping: usize) -> Arc<Self> {
        Arc::new(Self {
            rooms: Mutex::new(HashMap::new()),
            created: AtomicU64::new(0),
            settings,
            max_rooms,
            max_sleeping,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Kept>> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn evict(rooms: &mut HashMap<String, Kept>, code: &str) {
        if let Some(kept) = rooms.remove(code) {
            _ = kept.handle.commands.try_send(Cmd::Evict);
        }
    }

    /// Removes the room of this address that has slept longest, so that it can have another.
    pub(crate) fn make_way(&self, owner: IpAddr) {
        let mut rooms = self.lock();
        if let Some(code) = longest_asleep(&rooms, Some(owner)) {
            Self::evict(&mut rooms, &code);
        }
    }

    pub(crate) fn create(
        self: &Arc<Self>,
        game: &str,
        public: bool,
        max: u32,
        owner: IpAddr,
        slot: RoomSlot,
    ) -> Result<Handle, HubError> {
        let mut rooms = self.lock();
        if rooms.len() >= self.max_rooms {
            let code = longest_asleep(&rooms, None).ok_or(HubError::TooManyRooms)?;
            Self::evict(&mut rooms, &code);
        }
        let code =
            codes::generate(|candidate| rooms.contains_key(candidate)).ok_or(HubError::NoCode)?;
        let number = self.created.fetch_add(1, Ordering::Relaxed);
        let hub = Arc::clone(self);
        let sleeper = Arc::clone(self);
        let closing = code.clone();
        let handle = room::spawn(
            code.clone(),
            game.to_string(),
            public,
            max,
            self.settings,
            move || sleeper.trim_sleeping(),
            move || {
                let mut rooms = hub.lock();
                if rooms
                    .get(&closing)
                    .is_some_and(|kept| kept.number == number)
                {
                    rooms.remove(&closing);
                }
            },
        );
        rooms.insert(
            code,
            Kept {
                handle: handle.clone(),
                owner,
                number,
                _slot: slot,
            },
        );
        Ok(handle)
    }

    pub(crate) fn trim_sleeping(&self) {
        let mut rooms = self.lock();
        while rooms
            .values()
            .filter(|kept| kept.handle.meta.sleeping_since.load(Ordering::Relaxed) > 0)
            .count()
            > self.max_sleeping
        {
            let Some(code) = longest_asleep(&rooms, None) else {
                break;
            };
            Self::evict(&mut rooms, &code);
        }
    }

    pub(crate) fn asleep(&self) -> usize {
        self.lock()
            .values()
            .filter(|kept| kept.handle.meta.sleeping_since.load(Ordering::Relaxed) > 0)
            .count()
    }

    pub(crate) fn find(&self, code: &str, game: &str) -> Option<Handle> {
        self.lock()
            .get(code)
            .filter(|kept| kept.handle.meta.game == game)
            .map(|kept| kept.handle.clone())
    }

    pub(crate) fn public(
        &self,
        game: &str,
        after: Option<&str>,
        limit: usize,
    ) -> (Vec<Listed>, bool) {
        let mut found: Vec<Listed> = self
            .lock()
            .values()
            .map(|kept| &kept.handle.meta)
            .filter(|meta| meta.public && meta.game == game)
            .filter(|meta| meta.present.load(Ordering::Relaxed) > 0)
            .filter(|meta| after.is_none_or(|after| meta.code.as_str() > after))
            .map(|meta| listed(meta))
            .filter(|room| room.players > 0 && room.players < room.max)
            .collect();
        found.sort_by(|a, b| a.code.cmp(&b.code));
        let more = found.len() > limit;
        found.truncate(limit);
        (found, more)
    }

    pub(crate) fn all(&self) -> Vec<Arc<Meta>> {
        let mut metas: Vec<Arc<Meta>> = self
            .lock()
            .values()
            .map(|kept| Arc::clone(&kept.handle.meta))
            .collect();
        metas.sort_by(|a, b| a.code.cmp(&b.code));
        metas
    }
}

fn listed(meta: &Meta) -> Listed {
    Listed {
        code: meta.code.clone(),
        players: meta.players.load(Ordering::Relaxed),
        max: meta.max,
    }
}
