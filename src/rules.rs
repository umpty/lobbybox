use std::collections::BTreeMap;

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    pub min: i64,
    pub max: i64,
    pub per_minute: u32,
    pub repeat_seconds: u32,
    pub max_players: u32,
    pub keep_days: u32,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            min: 0,
            max: 1_000_000,
            per_minute: 6,
            repeat_seconds: 600,
            max_players: 8,
            keep_days: 365,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    TooLow,
    TooHigh,
    TooMany,
    Repeat,
}

impl Rules {
    pub fn check(
        &self,
        value: i64,
        last_minute: u32,
        same_value_recently: bool,
    ) -> Result<(), Refusal> {
        if value < self.min {
            Err(Refusal::TooLow)
        } else if value > self.max {
            Err(Refusal::TooHigh)
        } else if last_minute >= self.per_minute {
            Err(Refusal::TooMany)
        } else if same_value_recently {
            Err(Refusal::Repeat)
        } else {
            Ok(())
        }
    }

    pub fn valid(&self) -> Result<(), String> {
        if self.min > self.max {
            return Err("min is above max".into());
        }
        if self.max > 9_007_199_254_740_991 || self.min < -9_007_199_254_740_991 {
            return Err("values must stay within 2^53".into());
        }
        if self.per_minute == 0 || self.per_minute > 600 {
            return Err("per_minute must be 1 to 600".into());
        }
        if self.repeat_seconds > 86_400 {
            return Err("repeat_seconds is at most 86400".into());
        }
        if self.max_players < 2 || self.max_players > 64 {
            return Err("max_players must be 2 to 64".into());
        }
        if self.keep_days == 0 || self.keep_days > 3650 {
            return Err("keep_days must be 1 to 3650".into());
        }
        Ok(())
    }
}

pub fn parse_rules(text: &str) -> Result<BTreeMap<String, Rules>, String> {
    let table: BTreeMap<String, Rules> = toml::from_str(text).map_err(|error| error.to_string())?;
    for (game, rules) in &table {
        rules.valid().map_err(|why| format!("{game}: {why}"))?;
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_values_outside_the_range() {
        let rules = Rules {
            min: 10,
            max: 100,
            ..Rules::default()
        };
        assert_eq!(rules.check(9, 0, false), Err(Refusal::TooLow));
        assert_eq!(rules.check(101, 0, false), Err(Refusal::TooHigh));
        assert_eq!(rules.check(10, 0, false), Ok(()));
        assert_eq!(rules.check(100, 0, false), Ok(()));
    }

    #[test]
    fn refuses_too_many_and_repeats() {
        let rules = Rules {
            per_minute: 2,
            ..Rules::default()
        };
        assert_eq!(rules.check(5, 1, false), Ok(()));
        assert_eq!(rules.check(5, 2, false), Err(Refusal::TooMany));
        assert_eq!(rules.check(5, 0, true), Err(Refusal::Repeat));
    }

    #[test]
    fn parses_a_game_file() {
        let rules = parse_rules("[snake]\nmax = 5000\nper_minute = 3\n").unwrap();
        assert_eq!(rules["snake"].max, 5000);
        assert_eq!(rules["snake"].min, 0);
    }

    #[test]
    fn rejects_unknown_keys_and_nonsense() {
        assert!(parse_rules("[snake]\nmx = 1\n").is_err());
        assert!(parse_rules("[snake]\nmin = 5\nmax = 1\n").is_err());
        assert!(parse_rules("[snake]\nmax = 99999999999999999\n").is_err());
        assert!(parse_rules("[snake]\nper_minute = 0\n").is_err());
        assert!(parse_rules("[snake]\nmax_players = 1\n").is_err());
        assert!(parse_rules("[snake]\nkeep_days = 0\n").is_err());
        assert!(parse_rules("[snake]\nrepeat_seconds = 999999\n").is_err());
        assert!(parse_rules("snake = 3").is_err());
    }
}
