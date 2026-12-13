use std::{env, process::ExitCode};

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let first = args.next().unwrap_or_else(|| "--help".into());
    match (first.to_str(), args.next()) {
        (Some("-h" | "--help"), None) => {
            println!("ohmai — local coding agent sessions\n\nUsage: ohmai [--help | --version]");
        }
        (Some("-V" | "--version"), None) => println!(
            "ohmai {} (engine {})",
            env!("CARGO_PKG_VERSION"),
            ohmai_core::VERSION
        ),
        _ => {
            eprintln!("Unsupported arguments. Try 'ohmai --help'.");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
