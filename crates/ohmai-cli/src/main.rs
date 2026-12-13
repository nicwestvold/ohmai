use ohmai_core::{Coverage, Snapshot, claude, codex};
use std::{env, ffi::OsString, path::PathBuf, process::ExitCode, time::SystemTime};

const HELP: &str = "ohmai — local coding agent sessions

Usage: ohmai ls [--claude-dir DIR] [--codex-dir DIR] [--json]
       ohmai --help | --version

Supply at least one directory. Reads only direct .json (Claude) or .jsonl
(Codex) files. Reports recorded evidence without checking live processes.
An open Codex turn cannot tell us whether approval is needed.";

#[derive(Default)]
struct Listing {
    claude: Option<PathBuf>,
    codex: Option<PathBuf>,
    json: bool,
}

impl Listing {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Option<Self> {
        let mut options = Self::default();
        while let Some(flag) = args.next() {
            let slot = match flag.to_str()? {
                "--claude-dir" if options.claude.is_none() => &mut options.claude,
                "--codex-dir" if options.codex.is_none() => &mut options.codex,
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
        (options.claude.is_some() || options.codex.is_some()).then_some(options)
    }

    fn run(self) -> ExitCode {
        let mut reports = Vec::new();
        if let Some(root) = self.claude {
            reports.push(claude::scan(&root));
        }
        if let Some(root) = self.codex {
            reports.push(codex::scan(&root));
        }
        let snapshot = Snapshot {
            observed_at: SystemTime::now(),
            reports,
        };
        match ohmai_cli::render(&snapshot, self.json) {
            Ok(text) => println!("{text}"),
            Err(message) => {
                eprintln!("ohmai: {message}");
                return ExitCode::FAILURE;
            }
        }
        if snapshot
            .reports
            .iter()
            .any(|r| r.coverage != Coverage::Complete)
        {
            eprintln!("ohmai: incomplete scan. Check the input directories and file formats.");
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
        Some("ls") => {
            if let Some(options) = Listing::parse(args) {
                return options.run();
            }
            eprintln!("Expected --claude-dir DIR or --codex-dir DIR. Try 'ohmai --help'.");
            return ExitCode::from(2);
        }
        _ => {
            eprintln!("Unsupported arguments. Try 'ohmai --help'.");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
