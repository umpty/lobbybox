use std::io::Write;

use crate::util::clean;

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
