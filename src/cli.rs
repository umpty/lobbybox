use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;

use crate::config::{Config, Network, normalize_origin};
use crate::log;
use crate::rules::{Rules, parse_rules};
use crate::server;
use crate::store::{DB_FILE, backup_to, restore_from};

#[derive(Parser)]
#[command(
    name = "lobbybox",
    version,
    about = "Rooms and high scores for small browser games",
    arg_required_else_help = true,
    after_help = "Exit codes: 0 done, 1 failed, 2 wrong usage.\nExample: lobbybox serve --game snake --origin https://snake.example"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server
    Serve(Box<Serve>),
    /// Copy the scores to a file while the server runs
    Backup {
        /// The file to write, which must not exist
        file: PathBuf,
        /// Directory of the data
        #[arg(long, env = "LOBBYBOX_DATA")]
        data: Option<PathBuf>,
    },
    /// Replace the scores by those in a backup
    Restore {
        /// The backup to read
        file: PathBuf,
        /// Directory of the data
        #[arg(long, env = "LOBBYBOX_DATA")]
        data: Option<PathBuf>,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
    /// Ask a running server whether it is alive, for container health checks
    Health {
        /// Address the server listens on
        #[arg(long, env = "LOBBYBOX_LISTEN", default_value = "127.0.0.1:7878")]
        listen: SocketAddr,
    },
    /// Print the key of the owner page, for a server that runs in a container
    AdminKey {
        /// Directory of the data
        #[arg(long, env = "LOBBYBOX_DATA")]
        data: Option<PathBuf>,
    },
    /// Print a completion script
    Completions {
        /// The shell
        shell: Shell,
    },
    /// Print the manual page
    Man,
}

#[derive(clap::Args)]
struct Serve {
    /// A game that may use this server, repeat for more
    #[arg(long = "game", required = true, value_name = "NAME")]
    games: Vec<String>,
    /// An address a page may be served from, such as <https://snake.example>
    #[arg(long = "origin", required = true, value_name = "ORIGIN")]
    origins: Vec<String>,
    /// File with the rules of each game, as TOML tables named after the games
    #[arg(long, value_name = "FILE")]
    rules: Option<PathBuf>,
    /// Address and port to listen on
    #[arg(long, env = "LOBBYBOX_LISTEN", default_value = "127.0.0.1:7878")]
    listen: SocketAddr,
    /// Directory of the data
    #[arg(long, env = "LOBBYBOX_DATA")]
    data: Option<PathBuf>,
    /// Let players choose their name, within 16 letters, digits, spaces, hyphens and underscores
    #[arg(long)]
    free_names: bool,
    /// Pass on messages that hold a link
    #[arg(long)]
    allow_links: bool,
    /// Address or network of a proxy that sets X-Forwarded-For, such as 127.0.0.1 or 172.16.0.0/12, repeat for more
    #[arg(long = "trust-proxy", value_name = "ADDRESS")]
    trust_proxy: Vec<String>,
    /// Seconds a player keeps a place after the connection is lost
    #[arg(long, default_value_t = 60)]
    hold: u64,
    /// Seconds a room with nobody present is kept with its code and places
    #[arg(long, default_value_t = 1800)]
    sleep: u64,
    /// Rooms that may sleep at the same time, the oldest go first
    #[arg(long, default_value_t = 200)]
    max_sleeping: usize,
    /// Largest message in bytes
    #[arg(long, default_value_t = 16_384)]
    max_message: usize,
    /// Messages a second one socket may send
    #[arg(long, default_value_t = 30)]
    rate: u32,
    /// Bytes a second one socket may send
    #[arg(long, default_value_t = 32_768)]
    bytes_per_second: u32,
    /// Connections one address may hold
    #[arg(long, default_value_t = 64)]
    per_address: u32,
    /// Joins and room creations one address may make in a minute
    #[arg(long, default_value_t = 60)]
    joins_per_minute: u32,
    /// Scores one address may send in a minute
    #[arg(long, default_value_t = 30)]
    scores_per_minute: u32,
    /// Rooms one address may hold at the same time
    #[arg(long, default_value_t = 16)]
    rooms_per_address: u32,
    /// Rooms at the same time
    #[arg(long, default_value_t = 5000)]
    max_rooms: usize,
    /// Connections at the same time
    #[arg(long, default_value_t = 4096)]
    max_connections: usize,
}

pub fn data_dir(given: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = given {
        return Ok(path);
    }
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(base) = var("XDG_DATA_HOME") {
        return Ok(base.join("lobbybox"));
    }
    let home = var("HOME").ok_or("set --data: there is no home directory")?;
    if cfg!(target_os = "macos") {
        Ok(home.join("Library/Application Support/lobbybox"))
    } else {
        Ok(home.join(".local/share/lobbybox"))
    }
}

fn config_from(serve: Serve) -> Result<Config, String> {
    let rules = match &serve.rules {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            parse_rules(&text).map_err(|error| format!("{}: {error}", path.display()))?
        }
        None => BTreeMap::new(),
    };
    for game in rules.keys() {
        if !serve.games.contains(game) {
            return Err(format!(
                "the rules file has rules for {game}, which is not a --game"
            ));
        }
    }
    let games = serve
        .games
        .iter()
        .map(|game| {
            (
                game.clone(),
                rules.get(game).copied().unwrap_or_else(Rules::default),
            )
        })
        .collect();
    let origins = serve
        .origins
        .iter()
        .map(|origin| normalize_origin(origin))
        .collect::<Result<Vec<_>, _>>()?;
    let mut config = Config::new(data_dir(serve.data)?, games, origins);
    config.listen = serve.listen;
    config.free_names = serve.free_names;
    config.allow_links = serve.allow_links;
    config.trust_proxy = serve
        .trust_proxy
        .iter()
        .map(|text| Network::parse(text))
        .collect::<Result<Vec<_>, _>>()?;
    config.hold = Duration::from_secs(serve.hold);
    config.sleep = Duration::from_secs(serve.sleep);
    config.max_sleeping = serve.max_sleeping;
    config.max_message = serve.max_message;
    config.rate = serve.rate;
    config.bytes_per_second = serve.bytes_per_second;
    config.per_address = serve.per_address;
    config.joins_per_minute = serve.joins_per_minute;
    config.scores_per_minute = serve.scores_per_minute;
    config.rooms_per_address = serve.rooms_per_address;
    config.max_rooms = serve.max_rooms;
    config.max_connections = serve.max_connections;
    config.validate()?;
    Ok(config)
}

fn serve(config: Config) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(async {
        let mut running = server::start(config).await?;
        log::event(
            "listening",
            &[
                ("listen", &running.address().to_string()),
                (
                    "admin_key_file",
                    &running.admin_key_path().display().to_string(),
                ),
            ],
        );
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .map_err(|error| error.to_string())?;
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
            () = running.finished() => return Err("the server stopped".to_string()),
        }
        log::event("stopping", &[]);
        running.stop().await;
        Ok(())
    })
}

fn confirm(question: &str, err: &mut impl Write) -> Result<bool, String> {
    if !std::io::stdin().is_terminal() {
        return Err("this replaces data: add --yes when there is no terminal to ask".to_string());
    }
    write!(err, "{question} [y/N] ").map_err(|error| error.to_string())?;
    err.flush().map_err(|error| error.to_string())?;
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|error| error.to_string())?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

fn backup(file: &Path, data: Option<PathBuf>, out: &mut impl Write) -> Result<(), String> {
    let data = data_dir(data)?;
    let checked = backup_to(&data, file)?;
    writeln!(out, "wrote {} scores to {}", checked.rows, file.display())
        .map_err(|error| error.to_string())
}

fn restore(
    file: &Path,
    data: Option<PathBuf>,
    yes: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8, String> {
    let data = data_dir(data)?;
    let incoming = crate::store::check_file(file)?;
    let present = data.join(DB_FILE);
    let question = if let (true, Ok(now)) = (present.exists(), crate::store::check_file(&present)) {
        format!(
            "replace the {} scores in {} by the {} scores in {}?",
            now.rows,
            present.display(),
            incoming.rows,
            file.display()
        )
    } else if present.exists() {
        format!(
            "put the damaged {} aside and create it from the {} scores in {}?",
            present.display(),
            incoming.rows,
            file.display()
        )
    } else {
        format!(
            "create {} from the {} scores in {}?",
            present.display(),
            incoming.rows,
            file.display()
        )
    };
    if !yes {
        writeln!(err, "{question}").map_err(|error| error.to_string())?;
        if !confirm("go on", err)? {
            writeln!(err, "nothing was changed").map_err(|error| error.to_string())?;
            return Ok(1);
        }
    }
    let restored = restore_from(file, &data)?;
    if let Some(aside) = &restored.damaged {
        writeln!(
            out,
            "the database that was there was damaged and was put aside as {}",
            aside.display()
        )
        .map_err(|error| error.to_string())?;
    }
    writeln!(
        out,
        "restored {} scores into {}",
        restored.checked.rows,
        present.display()
    )
    .map_err(|error| error.to_string())?;
    if let Some(copy) = restored.kept {
        writeln!(out, "the earlier database is kept as {}", copy.display())
            .map_err(|error| error.to_string())?;
    }
    Ok(0)
}

fn health(listen: SocketAddr) -> Result<(), String> {
    use std::io::Read;
    let target = if listen.ip().is_unspecified() {
        SocketAddr::from(([127, 0, 0, 1], listen.port()))
    } else {
        listen
    };
    let wait = Duration::from_secs(3);
    let mut stream = std::net::TcpStream::connect_timeout(&target, wait)
        .map_err(|error| format!("{target}: {error}"))?;
    stream
        .set_read_timeout(Some(wait))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(wait))
        .map_err(|error| error.to_string())?;
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: health\r\nConnection: close\r\n\r\n")
        .map_err(|error| error.to_string())?;
    let mut answer = [0_u8; 32];
    let read = stream
        .read(&mut answer)
        .map_err(|error| error.to_string())?;
    if answer[..read].starts_with(b"HTTP/1.1 200") {
        Ok(())
    } else {
        Err(format!("{target} did not answer 200"))
    }
}

pub fn run(arguments: &[OsString], out: &mut impl Write, err: &mut impl Write) -> u8 {
    let cli = match Cli::try_parse_from(arguments) {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            let text = error.render().to_string();
            _ = if code == 0 {
                write!(out, "{text}")
            } else {
                write!(err, "{text}")
            };
            return u8::try_from(code).unwrap_or(2);
        }
    };
    let result = match cli.command {
        Command::Serve(options) => config_from(*options).and_then(serve).map(|()| 0),
        Command::Backup { file, data } => backup(&file, data, out).map(|()| 0),
        Command::Restore { file, data, yes } => restore(&file, data, yes, out, err),
        Command::Health { listen } => health(listen).map(|()| 0),
        Command::AdminKey { data } => data_dir(data)
            .and_then(|dir| {
                crate::store::data_dir_ready(&dir)?;
                crate::config::load_admin_key(&dir)
            })
            .and_then(|(key, _)| writeln!(out, "{key}").map_err(|error| error.to_string()))
            .map(|()| 0),
        Command::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "lobbybox", out);
            Ok(0)
        }
        Command::Man => clap_mangen::Man::new(Cli::command())
            .render(out)
            .map(|()| 0)
            .map_err(|error| error.to_string()),
    };
    match result {
        Ok(code) => code,
        Err(message) => {
            _ = writeln!(err, "lobbybox: {}", crate::util::clean(&message));
            1
        }
    }
}
