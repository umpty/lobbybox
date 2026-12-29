use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    t: String,
    game: Option<String>,
    name: Option<String>,
    code: Option<String>,
    public: Option<bool>,
    secret: Option<String>,
    to: Option<Address>,
    n: Option<u64>,
    #[serde(default, deserialize_with = "raw")]
    data: Option<Box<RawValue>>,
}

fn raw<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Box<RawValue>>, D::Error> {
    Box::<RawValue>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Address {
    Player(u32),
    Word(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum To {
    All,
    Host,
    Player(u32),
}

impl To {
    pub(crate) fn label(self) -> String {
        match self {
            Self::All => "all".into(),
            Self::Host => "host".into(),
            Self::Player(id) => id.to_string(),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Request {
    Join {
        game: String,
        name: Option<String>,
        code: Option<String>,
        public: bool,
    },
    Back {
        game: String,
        code: String,
        secret: String,
    },
    Send {
        to: To,
        n: Option<u64>,
        data: Box<RawValue>,
    },
    Leave,
}

pub(crate) fn parse(text: &str) -> Result<Request, &'static str> {
    let envelope: Envelope = serde_json::from_str(text).map_err(|_| "not a message")?;
    let Envelope {
        t,
        game,
        name,
        code,
        public,
        secret,
        to,
        n,
        data,
    } = envelope;
    match t.as_str() {
        "join" => {
            if secret.is_some() || to.is_some() || data.is_some() || n.is_some() {
                return Err("not a message");
            }
            Ok(Request::Join {
                game: game.ok_or("a join names a game")?,
                name,
                code,
                public: public.unwrap_or(false),
            })
        }
        "back" => {
            if name.is_some() || public.is_some() || to.is_some() || data.is_some() || n.is_some() {
                return Err("not a message");
            }
            Ok(Request::Back {
                game: game.ok_or("a return names a game")?,
                code: code.ok_or("a return names a room")?,
                secret: secret.ok_or("a return carries the secret")?,
            })
        }
        "send" => {
            if game.is_some()
                || name.is_some()
                || code.is_some()
                || public.is_some()
                || secret.is_some()
            {
                return Err("not a message");
            }
            let to = match to {
                None => To::All,
                Some(Address::Player(id)) => To::Player(id),
                Some(Address::Word(word)) if word == "all" => To::All,
                Some(Address::Word(word)) if word == "host" => To::Host,
                Some(Address::Word(_)) => return Err("unknown receiver"),
            };
            Ok(Request::Send {
                to,
                n,
                data: data.ok_or("a send carries data")?,
            })
        }
        "leave" => {
            if game.is_some()
                || name.is_some()
                || code.is_some()
                || public.is_some()
                || secret.is_some()
                || to.is_some()
                || data.is_some()
                || n.is_some()
            {
                return Err("not a message");
            }
            Ok(Request::Leave)
        }
        _ => Err("unknown message"),
    }
}

fn invisible(character: char) -> bool {
    character.is_whitespace()
        || character.is_control()
        || matches!(
            character,
            '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\u{00ad}'
        )
}

fn link_in_text(text: &str) -> bool {
    let squeezed: String = text
        .chars()
        .filter(|character| !invisible(*character))
        .flat_map(char::to_lowercase)
        .collect();
    ["://", "www.", "mailto:", "javascript:", "data:text"]
        .iter()
        .any(|needle| squeezed.contains(needle))
}

pub(crate) fn has_link(value: &Value) -> bool {
    match value {
        Value::String(text) => link_in_text(text),
        Value::Array(items) => items.iter().any(has_link),
        Value::Object(map) => map
            .iter()
            .any(|(key, item)| link_in_text(key) || has_link(item)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

#[derive(Serialize)]
pub(crate) struct Member<'a> {
    pub(crate) id: u32,
    pub(crate) name: &'a str,
    pub(crate) here: bool,
}

#[derive(Serialize)]
struct Joined<'a> {
    t: &'static str,
    code: &'a str,
    game: &'a str,
    you: u32,
    name: &'a str,
    secret: &'a str,
    host: u32,
    public: bool,
    hold: u64,
    sleep: u64,
    last_n: u64,
    max: usize,
    back: bool,
    players: &'a [Member<'a>],
}

#[derive(Serialize)]
struct Event<'a> {
    t: &'a str,
    id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
}

#[derive(Serialize)]
struct Delivery<'a> {
    t: &'static str,
    seq: u64,
    from: u32,
    to: &'a str,
    data: &'a RawValue,
}

#[derive(Serialize)]
struct Refused<'a> {
    t: &'static str,
    n: u64,
    r#type: &'a str,
    message: &'a str,
}

#[derive(Serialize)]
struct Ack {
    t: &'static str,
    n: u64,
}

#[derive(Serialize)]
struct Failure<'a> {
    t: &'static str,
    r#type: &'a str,
    message: &'a str,
}

fn text<T: Serialize>(value: &T) -> Arc<str> {
    serde_json::to_string(value).map_or_else(|_| Arc::from("{}"), Arc::from)
}

pub(crate) struct JoinedView<'a> {
    pub(crate) code: &'a str,
    pub(crate) game: &'a str,
    pub(crate) you: u32,
    pub(crate) name: &'a str,
    pub(crate) secret: &'a str,
    pub(crate) host: u32,
    pub(crate) public: bool,
    pub(crate) hold: u64,
    pub(crate) sleep: u64,
    pub(crate) last_n: u64,
    pub(crate) max: usize,
    pub(crate) back: bool,
    pub(crate) players: &'a [Member<'a>],
}

pub(crate) fn joined(view: &JoinedView<'_>) -> Arc<str> {
    text(&Joined {
        t: "joined",
        code: view.code,
        game: view.game,
        you: view.you,
        name: view.name,
        secret: view.secret,
        host: view.host,
        public: view.public,
        hold: view.hold,
        sleep: view.sleep,
        last_n: view.last_n,
        max: view.max,
        back: view.back,
        players: view.players,
    })
}

pub(crate) fn event(kind: &str, id: u32, name: Option<&str>) -> Arc<str> {
    text(&Event { t: kind, id, name })
}

pub(crate) fn delivery(seq: u64, from: u32, to: &str, data: &RawValue) -> Arc<str> {
    text(&Delivery {
        t: "msg",
        seq,
        from,
        to,
        data,
    })
}

pub(crate) fn refused(n: u64, kind: &str, message: &str) -> Arc<str> {
    text(&Refused {
        t: "refused",
        n,
        r#type: kind,
        message,
    })
}

pub(crate) fn replaced() -> Arc<str> {
    Arc::from("{\"t\":\"replaced\"}")
}

pub(crate) fn ack(n: u64) -> Arc<str> {
    text(&Ack { t: "ack", n })
}

pub(crate) fn failure(kind: &str, message: &str) -> Arc<str> {
    text(&Failure {
        t: "error",
        r#type: kind,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn parses_the_four_requests() {
        assert!(matches!(
            parse(r#"{"t":"join","game":"snake","name":"Ann"}"#),
            Ok(Request::Join { public: false, .. })
        ));
        assert!(matches!(
            parse(r#"{"t":"join","game":"snake","code":"BCDF","public":true}"#),
            Ok(Request::Join { public: true, .. })
        ));
        assert!(matches!(
            parse(r#"{"t":"back","game":"s","code":"BCDF","secret":"x"}"#),
            Ok(Request::Back { .. })
        ));
        assert!(matches!(
            parse(r#"{"t":"send","data":{"x":1}}"#),
            Ok(Request::Send { to: To::All, .. })
        ));
        assert!(matches!(
            parse(r#"{"t":"send","to":"host","data":1}"#),
            Ok(Request::Send { to: To::Host, .. })
        ));
        assert!(matches!(
            parse(r#"{"t":"send","to":3,"data":null}"#),
            Ok(Request::Send {
                to: To::Player(3),
                ..
            })
        ));
        assert!(matches!(parse(r#"{"t":"leave"}"#), Ok(Request::Leave)));
    }

    #[test]
    fn refuses_what_is_not_a_message() {
        for bad in [
            "",
            "[]",
            "null",
            "{}",
            r#"{"t":"nope"}"#,
            r#"{"t":"join"}"#,
            r#"{"t":"join","game":"s","extra":1}"#,
            r#"{"t":"join","game":"s","data":1}"#,
            r#"{"t":"back","game":"s","code":"BCDF"}"#,
            r#"{"t":"send"}"#,
            r#"{"t":"send","to":"everyone","data":1}"#,
            r#"{"t":"send","to":-1,"data":1}"#,
            r#"{"t":"send","game":"s","data":1}"#,
            r#"{"t":"leave","data":1}"#,
            r#"{"t":"send","data":1"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn finds_links_in_every_place() {
        for linked in [
            r#""see http://x""#,
            r#"{"a":["HTTPS://x"]}"#,
            r#""go to www.x""#,
            r#"{"www.x":1}"#,
            r#""h\u0074tp\u003a//x""#,
            r#""http:\u200b//x""#,
            r#""mailto:a@b""#,
            r#""JavaScript:1""#,
            r#""ht tp : / / x""#,
        ] {
            assert!(has_link(&value(linked)), "{linked}");
        }
        for clean in [
            r#"{"x":4,"y":7}"#,
            r#""hello""#,
            "[1,null,true]",
            r#""a:b""#,
        ] {
            assert!(!has_link(&value(clean)), "{clean}");
        }
    }

    #[test]
    fn builds_messages_that_parse_back() {
        let raw = RawValue::from_string("{\"x\":1}".into()).unwrap();
        let line = delivery(5, 2, "all", &raw);
        let back = value(&line);
        assert_eq!(
            (
                back["t"].as_str(),
                back["seq"].as_u64(),
                back["data"]["x"].as_i64()
            ),
            (Some("msg"), Some(5), Some(1))
        );
        assert_eq!(value(&failure("rate", "slow down"))["type"], "rate");
        assert_eq!(value(&event("left", 3, None)).get("name"), None);
        assert_eq!(value(&event("join", 3, Some("Ann")))["name"], "Ann");
    }
}
