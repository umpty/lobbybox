use crate::util::random_below;

const FIRST: [&str; 20] = [
    "Brave", "Calm", "Clever", "Cosy", "Eager", "Gentle", "Happy", "Jolly", "Kind", "Lucky",
    "Merry", "Nimble", "Polite", "Proud", "Quick", "Quiet", "Sunny", "Swift", "Witty", "Zesty",
];
const SECOND: [&str; 20] = [
    "Badger", "Beaver", "Camel", "Crane", "Dolphin", "Falcon", "Fox", "Gecko", "Heron", "Koala",
    "Lemur", "Llama", "Moose", "Otter", "Panda", "Puffin", "Seal", "Tiger", "Walrus", "Wombat",
];

pub(crate) const MAX_NAME: usize = 16;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NameError {
    Invalid,
    Taken,
}

pub(crate) fn assigned() -> String {
    format!("{} {}", FIRST[random_below(20)], SECOND[random_below(20)])
}

pub(crate) fn on_list(name: &str) -> bool {
    name.split_once(' ')
        .is_some_and(|(first, second)| FIRST.contains(&first) && SECOND.contains(&second))
}

pub(crate) fn free_name_ok(name: &str) -> bool {
    let count = name.chars().count();
    if count == 0 || count > MAX_NAME || name.starts_with(' ') || name.ends_with(' ') {
        return false;
    }
    if name.contains("  ") || !name.chars().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'))
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    !(lower.contains("http") || lower.contains("www"))
}

pub(crate) fn resolve(
    requested: Option<&str>,
    free: bool,
    taken: impl Fn(&str) -> bool,
) -> Result<String, NameError> {
    if let Some(name) = requested {
        if free {
            if !free_name_ok(name) {
                return Err(NameError::Invalid);
            }
            return if taken(name) {
                Err(NameError::Taken)
            } else {
                Ok(name.to_string())
            };
        }
        if on_list(name) && !taken(name) {
            return Ok(name.to_string());
        }
    }
    for _ in 0..200 {
        let name = assigned();
        if !taken(&name) {
            return Ok(name);
        }
    }
    Err(NameError::Taken)
}

pub(crate) fn score_name_ok(name: &str, free: bool) -> bool {
    if free {
        free_name_ok(name)
    } else {
        on_list(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assigned_names_are_on_the_list() {
        for _ in 0..50 {
            assert!(on_list(&assigned()));
        }
        assert!(!on_list("Brave Dragon"));
        assert!(!on_list("Ann"));
    }

    #[test]
    fn default_mode_ignores_names_that_are_not_on_the_list() {
        let name = resolve(Some("Ann"), false, |_| false).unwrap();
        assert!(on_list(&name));
        assert_eq!(
            resolve(Some("Calm Fox"), false, |_| false).unwrap(),
            "Calm Fox"
        );
        assert_ne!(
            resolve(Some("Calm Fox"), false, |n| n == "Calm Fox").unwrap(),
            "Calm Fox"
        );
    }

    #[test]
    fn free_mode_limits_length_and_characters() {
        assert_eq!(resolve(Some("Ann"), true, |_| false).unwrap(), "Ann");
        assert_eq!(resolve(Some("Ann"), true, |_| true), Err(NameError::Taken));
        for bad in [
            "",
            " Ann",
            "Ann ",
            "A  nn",
            "12345",
            "abcdefghijklmnopq",
            "a.b",
            "x/y",
            "<b>",
            "http",
            "visit WWW",
            "ol\u{e9}",
            "a\nb",
            "a\u{200b}b",
        ] {
            assert_eq!(
                resolve(Some(bad), true, |_| false),
                Err(NameError::Invalid),
                "{bad:?}"
            );
        }
        assert!(free_name_ok("abcdefghijklmnop"));
    }

    #[test]
    fn score_names_follow_the_same_rule() {
        assert!(score_name_ok("Calm Fox", false));
        assert!(!score_name_ok("Ann", false));
        assert!(score_name_ok("Ann", true));
    }
}
