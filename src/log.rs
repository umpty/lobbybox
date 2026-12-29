use std::io::Write;

use std::sync::atomic::{AtomicI64, Ordering};

use crate::util::{clean, unix_now};

pub(crate) struct Throttle(AtomicI64);

impl Throttle {
    pub(crate) const fn new() -> Self {
        Self(AtomicI64::new(0))
    }

    pub(crate) fn allow(&self) -> bool {
        let now = unix_now();
        if now - self.0.load(Ordering::Relaxed) >= 60 {
            self.0.store(now, Ordering::Relaxed);
            true
        } else {
            false
        }
    }
}

pub(crate) fn event(message: &str, fields: &[(&str, &str)]) {
    let mut line = clean(message);
    for (key, value) in fields {
        line.push(' ');
        line.push_str(&clean(key));
        line.push('=');
        line.push_str(&clean(value));
    }
    let mut err = std::io::stderr().lock();
    _ = writeln!(err, "{line}");
}
