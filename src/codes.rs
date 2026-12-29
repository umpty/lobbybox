use crate::util::random_below;

const ALPHABET: &[u8; 15] = b"BCDFGHJKMPRSTXZ";
const BLOCKED: [&str; 8] = ["FCK", "FKS", "SHT", "CNT", "DCK", "KKK", "SXS", "PRN"];
pub(crate) const LENGTH: usize = 4;

pub(crate) fn blocked(code: &str) -> bool {
    BLOCKED.iter().any(|word| code.contains(word))
}

pub(crate) fn generate(taken: impl Fn(&str) -> bool) -> Option<String> {
    for _ in 0..100 {
        let code: String = (0..LENGTH)
            .map(|_| char::from(ALPHABET[random_below(ALPHABET.len())]))
            .collect();
        if !blocked(&code) && !taken(&code) {
            return Some(code);
        }
    }
    None
}

pub(crate) fn parse(text: &str) -> Option<String> {
    let code = text.to_ascii_uppercase();
    (code.len() == LENGTH && code.bytes().all(|byte| ALPHABET.contains(&byte))).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_use_letters_that_do_not_look_alike() {
        for _ in 0..200 {
            let code = generate(|_| false).unwrap();
            assert_eq!(code.len(), 4);
            assert!(code.bytes().all(|byte| ALPHABET.contains(&byte)));
            assert!(!code.contains(['A', 'E', 'I', 'O', 'U', 'L', 'Q', 'V', 'W', 'Y', 'N']));
        }
    }

    #[test]
    fn no_code_holds_a_blocked_word() {
        assert!(blocked("SHTB"));
        assert!(!blocked("BCDF"));
        for _ in 0..500 {
            assert!(!blocked(&generate(|_| false).unwrap()));
        }
    }

    #[test]
    fn gives_up_when_every_code_is_taken() {
        assert_eq!(generate(|_| true), None);
    }

    #[test]
    fn parses_only_valid_codes() {
        assert_eq!(parse("bcdf").as_deref(), Some("BCDF"));
        for bad in ["", "BCD", "BCDFG", "BCDA", "BC DF", "bcd\u{e9}", "B\0DF"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }
}
