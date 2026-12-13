mod usage;
use ohmai_core::{Coverage, Observer, Sources};
use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
    time::SystemTime,
};

const HELP: &str = "ohmai — local coding agent sessions

Usage: ohmai ls [--claude-dir DIR] [--codex-dir DIR] [--pi-dir DIR] [--json]
       ohmai watch [--codex-server] [--claude-dir DIR] [--codex-dir DIR] [--pi-dir DIR] [--json]
       ohmai usage [--today | --month | --since YYYY-MM-DD] [--agent claude|codex|pi]
                   [--project DIR] [--session ID] [--by agent|model] [--json]
       ohmai --help | --version

Defaults to Claude, Codex (24h plus live macOS writers) and the ohmai Pi extension.
Any directory flag switches to file replay only, without process checks.
On Unix, --codex-server adds live waits from an existing local Codex socket.
Live watch saves usage locally. Usage catches up and defaults to this month.
Watch prints changes until Ctrl-C. --json streams versioned NDJSON.";

#[derive(Default)]
struct Listing {
    claude: Option<PathBuf>,
    codex: Option<PathBuf>,
    pi: Option<PathBuf>,
    json: bool,
    server: bool,
}

impl Listing {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Option<Self> {
        let mut options = Self::default();
        while let Some(flag) = args.next() {
            let slot = match flag.to_str()? {
                "--claude-dir" if options.claude.is_none() => &mut options.claude,
                "--codex-dir" if options.codex.is_none() => &mut options.codex,
                "--pi-dir" if options.pi.is_none() => &mut options.pi,
                #[cfg(unix)]
                "--codex-server" if !options.server => {
                    options.server = true;
                    continue;
                }
                "--json" if !options.json => {
                    options.json = true;
                    continue;
                }
                _ => return None,
            };
            let dir = args.next()?;
            if dir.is_empty() || dir.as_encoded_bytes().starts_with(b"-") {
                return None;
            }
            *slot = Some(dir.into());
        }
        if options.server
            && (options.claude.is_some() || options.codex.is_some() || options.pi.is_some())
        {
            return None;
        }
        Some(options)
    }

    fn observer(self) -> Option<Observer> {
        if self.claude.is_some() || self.codex.is_some() || self.pi.is_some() {
            return Some(Observer::new(Sources::Replay {
                claude: self.claude,
                codex: self.codex,
                pi: self.pi,
            }));
        }
        let home = env::home_dir()?;
        let root = |name: &str, default: &str| {
            env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(default))
                .join("sessions")
        };
        Some(Observer::new(Sources::Live {
            claude: root("CLAUDE_CONFIG_DIR", ".claude"),
            codex: root("CODEX_HOME", ".codex"),
            pi: home.join("Library/Application Support/ohmai/pi"),
        }))
    }

    fn run(self, watch: bool) -> ExitCode {
        if self.server && !watch {
            eprintln!("--codex-server requires live watch");
            return ExitCode::from(2);
        }
        #[cfg(unix)]
        let server = self.server;
        let json = self.json;
        let Some(mut observer) = self.observer() else {
            eprintln!("ohmai: cannot locate home directory");
            return ExitCode::FAILURE;
        };
        #[cfg(unix)]
        if server {
            observer = observer.with_codex_server();
        }
        if watch {
            return match ohmai_cli::watch(observer, json, io::stdout().lock()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("ohmai: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        let snapshot = observer.snapshot(SystemTime::now());
        match ohmai_cli::render(&snapshot, json) {
            Ok(text) => {
                if let Err(e) = writeln!(io::stdout().lock(), "{text}") {
                    return if e.kind() == io::ErrorKind::BrokenPipe {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::FAILURE
                    };
                }
            }
            Err(message) => {
                eprintln!("ohmai: {message}");
                return ExitCode::FAILURE;
            }
        }
        if snapshot
            .reports
            .iter()
            .any(|r| matches!(r.coverage, Coverage::Partial | Coverage::Unavailable))
        {
            eprintln!("ohmai: incomplete scan. Check source access, file formats and scan limits.");
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        }
    }
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let first = args.next().unwrap_or_else(|| "--help".into());
    match first.to_str() {
        Some("-h" | "--help") if args.len() == 0 => println!("{HELP}"),
        Some("-V" | "--version") if args.len() == 0 => println!(
            "ohmai {} (engine {})",
            env!("CARGO_PKG_VERSION"),
            ohmai_core::VERSION
        ),
        Some("usage") => return usage::run(args),
        Some(command @ ("ls" | "watch")) => {
            let mut args = args.peekable();
            if args.len() == 1
                && matches!(args.peek().and_then(|v| v.to_str()), Some("-h" | "--help"))
            {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            if let Some(options) = Listing::parse(args) {
                return options.run(command == "watch");
            }
            eprintln!("Invalid listing arguments. Try 'ohmai --help'.");
            return ExitCode::from(2);
        }
        _ => {
            eprintln!("Unsupported arguments. Try 'ohmai --help'.");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
