use std::io::Write;

use std::sync::atomic::{AtomicI64, Ordering};

use crate::util::{clean, unix_now};

pub(crate) struct Throttle(AtomicI64);

impl Throttle {
    pub(crate) const fn new() -> Self {
        Self(AtomicI64::new(0))
    }

    pub(crate) fn allow(&self) -> bool {
        if CAPTURE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
        {
            return true;
        }
        let now = unix_now();
        if now - self.0.load(Ordering::Relaxed) >= 60 {
            self.0.store(now, Ordering::Relaxed);
            true
        } else {
            false
        }
    }
}

static CAPTURE: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

pub(crate) fn capture() {
    *CAPTURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Vec::new());
}

pub(crate) fn captured() -> Vec<String> {
    CAPTURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .unwrap_or_default()
}

pub(crate) fn event(message: &str, fields: &[(&str, &str)]) {
    let mut line = clean(message);
    for (key, value) in fields {
        line.push(' ');
        line.push_str(&clean(key));
        line.push('=');
        line.push_str(&clean(value));
    }
    if let Some(lines) = CAPTURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_mut()
    {
        lines.push(line.clone());
    }
    let mut err = std::io::stderr().lock();
    _ = writeln!(err, "{line}");
}
