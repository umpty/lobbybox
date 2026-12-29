#![forbid(unsafe_code)]

mod app;
mod cli;
mod codes;
mod config;
mod http;
mod hub;
mod limits;
mod log;
mod names;
mod protocol;
mod room;
mod rules;
mod server;
mod socket;
mod store;
mod util;

pub use cli::{data_dir, run};
pub use config::{Config, normalize_origin, valid_game};
pub use http::OPENAPI;
pub use rules::{Refusal, Rules, parse_rules};
pub use server::{Running, start};
