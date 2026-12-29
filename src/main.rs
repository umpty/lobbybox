#![forbid(unsafe_code)]

use std::io;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().collect();
    ExitCode::from(lobbybox::run(
        &arguments,
        &mut io::stdout().lock(),
        &mut io::stderr(),
    ))
}
