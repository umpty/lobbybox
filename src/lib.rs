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
pub use config::{Config, Network, normalize_origin, valid_game};
pub use http::OPENAPI;
pub use rules::{Refusal, Rules, parse_rules};
pub use server::{Running, start};

#[doc(hidden)]
pub fn capture_log() {
    log::capture();
}

#[doc(hidden)]
#[must_use]
pub fn captured_log() -> Vec<String> {
    log::captured()
}

#[doc(hidden)]
pub mod fuzzing {
    use serde_json::Value;

    use crate::protocol::{self, Request};

    #[must_use]
    pub fn parse(text: &str) -> bool {
        protocol::parse(text).is_ok()
    }

    #[must_use]
    pub fn link(text: &str) -> bool {
        serde_json::from_str::<Value>(text).is_ok_and(|value| protocol::has_link(&value))
    }

    /// Passes a message on and checks that what arrives is the value that was sent.
    ///
    /// # Panics
    ///
    /// When the delivered data differs from the data that was sent.
    #[must_use]
    pub fn relay(text: &str) -> bool {
        let Ok(Request::Send { to, data, .. }) = protocol::parse(text) else {
            return false;
        };
        let sent: Value = serde_json::from_str(data.get()).expect("the parser gave valid data");
        let line = protocol::delivery(1, 1, &to.label(), &data);
        let arrived: Value = serde_json::from_str(&line).expect("the delivery is valid json");
        assert_eq!(arrived["data"], sent, "what arrives is what was sent");
        true
    }
}

#[cfg(test)]
mod tests {
    use super::fuzzing;

    #[test]
    fn the_functions_for_fuzzing_agree_with_the_program() {
        assert!(fuzzing::parse(r#"{"t":"leave"}"#));
        assert!(!fuzzing::parse("{"));
        assert!(fuzzing::link(r#""http://x""#));
        assert!(!fuzzing::link("not json"));
        assert!(fuzzing::relay(
            r#"{"t":"send","to":"host","data":{"a":[1,2,{"b":null}]}}"#
        ));
        assert!(!fuzzing::relay(r#"{"t":"leave"}"#));
    }
}
