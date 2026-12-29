use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::rules::Rules;
use crate::util::{hex, random_bytes};

#[derive(Debug, Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub data: PathBuf,
    pub games: BTreeMap<String, Rules>,
    pub origins: Vec<String>,
    pub free_names: bool,
    pub allow_links: bool,
    pub trust_proxy: Vec<Network>,
    pub hold: Duration,
    pub sleep: Duration,
    pub max_sleeping: usize,
    pub max_message: usize,
    pub pre_join_max: usize,
    pub join_timeout: Duration,
    pub rate: u32,
    pub bytes_per_second: u32,
    pub per_address: u32,
    pub max_rooms: usize,
    pub rooms_per_address: u32,
    pub max_connections: usize,
    pub outbox: usize,
    pub room_inbox: usize,
    pub ping_every: Duration,
    pub silence: Duration,
    pub write_timeout: Duration,
    pub strike_ban: Duration,
    pub room_rate: u32,
    pub joins_per_minute: u32,
    pub failures_per_minute: u32,
    pub scores_per_minute: u32,
}

impl Config {
    pub fn new(data: PathBuf, games: BTreeMap<String, Rules>, origins: Vec<String>) -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 7878)),
            data,
            games,
            origins,
            free_names: false,
            allow_links: false,
            trust_proxy: Vec::new(),
            hold: Duration::from_secs(60),
            sleep: Duration::from_mins(30),
            max_sleeping: 200,
            max_message: 16 * 1024,
            pre_join_max: 1024,
            join_timeout: Duration::from_secs(5),
            rate: 30,
            bytes_per_second: 32 * 1024,
            per_address: 64,
            max_rooms: 5000,
            rooms_per_address: 16,
            max_connections: 4096,
            outbox: 256,
            room_inbox: 256,
            ping_every: Duration::from_secs(5),
            silence: Duration::from_secs(15),
            write_timeout: Duration::from_secs(5),
            strike_ban: Duration::from_secs(10),
            room_rate: 600,
            joins_per_minute: 60,
            failures_per_minute: 10,
            scores_per_minute: 30,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.games.is_empty() {
            return Err("name at least one game with --game".into());
        }
        for game in self.games.keys() {
            if !valid_game(game) {
                return Err(format!(
                    "{game:?} is not a game name: use lowercase letters, digits and hyphens"
                ));
            }
        }
        if self.origins.is_empty() {
            return Err("name at least one --origin".into());
        }
        let checks = [
            (
                self.hold.as_secs() >= 1 && self.hold.as_secs() <= 3600,
                "hold must be 1 to 3600 seconds",
            ),
            (
                self.max_message >= 256 && self.max_message <= 1 << 20,
                "max-message must be 256 to 1048576 bytes",
            ),
            (
                self.rate >= 1 && self.rate <= 10_000,
                "rate must be 1 to 10000 messages a second",
            ),
            (
                self.bytes_per_second >= 256 && self.bytes_per_second <= 1 << 30,
                "bytes-per-second must be 256 to 1073741824",
            ),
            (
                self.rooms_per_address >= 1,
                "rooms-per-address must be at least 1",
            ),
            (self.per_address >= 1, "per-address must be at least 1"),
            (
                self.joins_per_minute >= 1,
                "joins-per-minute must be at least 1",
            ),
            (
                self.scores_per_minute >= 1,
                "scores-per-minute must be at least 1",
            ),
            (
                self.max_rooms >= 1 && self.max_rooms <= 1_000_000,
                "max-rooms must be 1 to 1000000",
            ),
            (
                self.max_connections >= 1 && self.max_connections <= 1_000_000,
                "max-connections must be 1 to 1000000",
            ),
            (
                self.outbox >= 4 && self.outbox <= 4096,
                "outbox must be 4 to 4096 messages",
            ),
        ];
        for (ok, message) in checks {
            if !ok {
                return Err(message.into());
            }
        }
        Ok(())
    }

    pub(crate) fn trusts(&self, peer: std::net::IpAddr) -> bool {
        self.trust_proxy
            .iter()
            .any(|network| network.contains(peer))
    }

    pub(crate) fn origin_allowed(&self, origin: &str) -> bool {
        let lower = origin.to_ascii_lowercase();
        self.origins.contains(&lower)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Network {
    address: std::net::IpAddr,
    bits: u8,
}

impl Network {
    pub fn parse(text: &str) -> Result<Self, String> {
        let (address, bits) = match text.split_once('/') {
            Some((address, bits)) => (address, Some(bits)),
            None => (text, None),
        };
        let address: std::net::IpAddr = address.parse().map_err(|_| {
            format!("{text:?} is not an address or a network such as 172.16.0.0/12")
        })?;
        let longest = if address.is_ipv4() { 32 } else { 128 };
        let bits = match bits {
            Some(bits) => bits
                .parse::<u8>()
                .ok()
                .filter(|bits| *bits <= longest)
                .ok_or_else(|| format!("{text:?} has a length that does not fit"))?,
            None => longest,
        };
        Ok(Self { address, bits })
    }

    #[must_use]
    pub fn contains(&self, candidate: std::net::IpAddr) -> bool {
        fn number(address: std::net::IpAddr) -> u128 {
            match address {
                std::net::IpAddr::V4(v4) => u128::from(u32::from(v4)),
                std::net::IpAddr::V6(v6) => u128::from(v6),
            }
        }
        let candidate = match candidate {
            std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(candidate, std::net::IpAddr::V4),
            v4 @ std::net::IpAddr::V4(_) => v4,
        };
        if candidate.is_ipv4() != self.address.is_ipv4() {
            return false;
        }
        let width: u32 = if self.address.is_ipv4() { 32 } else { 128 };
        let shift = width - u32::from(self.bits);
        let (a, b) = (number(candidate), number(self.address));
        shift >= 128 || (a >> shift) == (b >> shift)
    }
}

pub fn valid_game(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub fn normalize_origin(text: &str) -> Result<String, String> {
    let lower = text.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or_else(|| format!("{text:?} is not an origin: it starts with http:// or https://"))?;
    let host_ok = !rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
        && !rest.starts_with(['.', '-', ':']);
    if !host_ok {
        return Err(format!(
            "{text:?} is not an origin: write scheme, host and port only"
        ));
    }
    Ok(lower)
}

pub(crate) fn load_admin_key(data: &Path) -> Result<(String, PathBuf), String> {
    let path = data.join("admin.key");
    if !path.exists() {
        let key = hex(&random_bytes::<32>());
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
        writeln!(file, "{key}").map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        return Ok((key, path));
    }
    let mode = fs::metadata(&path)
        .map_err(|error| error.to_string())?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        return Err(format!(
            "{} can be read by others: run chmod 600 on it",
            path.display()
        ));
    }
    let text = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let key = text.trim().to_string();
    if key.len() < 32 || !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(format!(
            "{} holds no key of at least 32 characters",
            path.display()
        ));
    }
    Ok((key, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        let games = BTreeMap::from([("snake".to_string(), Rules::default())]);
        Config::new(
            PathBuf::from("/nonexistent"),
            games,
            vec!["https://a.example".into()],
        )
    }

    #[test]
    fn a_default_config_is_valid_and_the_checks_bite() {
        assert!(config().validate().is_ok());
        let mut bad = config();
        bad.games.clear();
        assert!(bad.validate().is_err());
        let mut bad = config();
        bad.origins.clear();
        assert!(bad.validate().is_err());
        for change in [
            |c: &mut Config| c.hold = Duration::from_secs(0),
            |c: &mut Config| c.max_message = 10,
            |c: &mut Config| c.rate = 0,
            |c: &mut Config| c.bytes_per_second = 10,
            |c: &mut Config| c.per_address = 0,
            |c: &mut Config| c.max_rooms = 0,
            |c: &mut Config| c.max_connections = 0,
            |c: &mut Config| c.outbox = 1,
        ] {
            let mut bad = config();
            change(&mut bad);
            assert!(bad.validate().is_err());
        }
    }

    #[test]
    fn networks_match_addresses_by_prefix() {
        let net = Network::parse("172.16.0.0/12").unwrap();
        assert!(net.contains("172.31.255.1".parse().unwrap()));
        assert!(!net.contains("172.32.0.1".parse().unwrap()));
        assert!(!net.contains("::1".parse().unwrap()));
        assert!(
            Network::parse("127.0.0.1")
                .unwrap()
                .contains("127.0.0.1".parse().unwrap())
        );
        assert!(
            !Network::parse("127.0.0.1")
                .unwrap()
                .contains("127.0.0.2".parse().unwrap())
        );
        assert!(
            Network::parse("::1")
                .unwrap()
                .contains("::1".parse().unwrap())
        );
        assert!(Network::parse("::ffff:127.0.0.1").is_ok());
        assert!(
            Network::parse("10.0.0.1")
                .unwrap()
                .contains("::ffff:10.0.0.1".parse().unwrap())
        );
        assert!(
            Network::parse("0.0.0.0/0")
                .unwrap()
                .contains("8.8.8.8".parse().unwrap())
        );
        for bad in ["", "nope", "10.0.0.0/33", "10.0.0.0/x", "::1/129"] {
            assert!(Network::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn game_names_are_plain() {
        assert!(valid_game("snake"));
        assert!(valid_game("tap-race2"));
        for bad in ["", "Snake", "2snake", "a b", "a/b", "a.b", &"a".repeat(33)] {
            assert!(!valid_game(bad), "{bad:?}");
        }
    }

    #[test]
    fn origins_are_scheme_host_and_port() {
        assert_eq!(
            normalize_origin("HTTPS://Snake.Example").unwrap(),
            "https://snake.example"
        );
        assert_eq!(
            normalize_origin("http://localhost:8000").unwrap(),
            "http://localhost:8000"
        );
        for bad in [
            "*",
            "snake.example",
            "https://",
            "https://a.example/",
            "https://a b",
            "https://u@a.example",
            "ftp://a",
        ] {
            assert!(normalize_origin(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn matches_origins_without_regard_to_case() {
        assert!(config().origin_allowed("https://A.example"));
        assert!(!config().origin_allowed("https://a.example.evil"));
        assert!(!config().origin_allowed("null"));
    }

    #[test]
    fn the_admin_key_is_made_once_and_kept_private() {
        let dir = std::env::temp_dir().join(format!("lobbybox-key-{}", std::process::id()));
        _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (first, path) = load_admin_key(&dir).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(load_admin_key(&dir).unwrap().0, first);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_admin_key(&dir).unwrap_err().contains("chmod 600"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&path, "short\n").unwrap();
        assert!(load_admin_key(&dir).is_err());
        _ = fs::remove_dir_all(&dir);
    }
}
