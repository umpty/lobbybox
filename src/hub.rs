use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};

use crate::codes;
use crate::limits::RoomSlot;
use crate::room::{self, Handle, Meta, Settings};

#[derive(Default)]
pub(crate) struct Stats {
    pub(crate) connections: AtomicU64,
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

pub(crate) struct Hub {
    rooms: Mutex<HashMap<String, Handle>>,
    settings: Settings,
    max_rooms: usize,
}

pub(crate) struct Listed {
    pub(crate) code: String,
    pub(crate) players: u32,
    pub(crate) max: u32,
}

impl Hub {
    pub(crate) fn new(settings: Settings, max_rooms: usize) -> Arc<Self> {
        Arc::new(Self {
            rooms: Mutex::new(HashMap::new()),
            settings,
            max_rooms,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Handle>> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn create(
        self: &Arc<Self>,
        game: &str,
        public: bool,
        max: u32,
        slot: RoomSlot,
    ) -> Result<Handle, HubError> {
        let mut rooms = self.lock();
        if rooms.len() >= self.max_rooms {
            return Err(HubError::TooManyRooms);
        }
        let code =
            codes::generate(|candidate| rooms.contains_key(candidate)).ok_or(HubError::NoCode)?;
        let hub = Arc::clone(self);
        let closing = code.clone();
        let handle = room::spawn(
            code.clone(),
            game.to_string(),
            public,
            max,
            self.settings,
            move || {
                hub.lock().remove(&closing);
                drop(slot);
            },
        );
        rooms.insert(code, handle.clone());
        Ok(handle)
    }

    pub(crate) fn find(&self, code: &str, game: &str) -> Option<Handle> {
        self.lock()
            .get(code)
            .filter(|handle| handle.meta.game == game)
            .cloned()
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
            .map(|handle| &handle.meta)
            .filter(|meta| meta.public && meta.game == game)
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
            .map(|handle| Arc::clone(&handle.meta))
            .collect();
        metas.sort_by(|a, b| a.code.cmp(&b.code));
        metas
    }
}

fn listed(meta: &Meta) -> Listed {
    Listed {
        code: meta.code.clone(),
        players: meta.players.load(std::sync::atomic::Ordering::Relaxed),
        max: meta.max,
    }
}
