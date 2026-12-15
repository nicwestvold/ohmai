use ohmai_usage::{Agent, Config, Period, Query, Report, Totals};
use std::{
    ffi::OsString,
    fmt::Write as _,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

fn parse(mut args: impl Iterator<Item = OsString>) -> Option<(Query, bool)> {
    let mut q = Query::default();
    let mut json = false;
    let mut period = None;
    let mut by = None;
    while let Some(flag) = args.next() {
        let mut value = || {
            args.next()?
                .into_string()
                .ok()
                .filter(|s| !s.is_empty() && !s.starts_with('-'))
        };
        match flag.to_str()? {
            "--today" if period.is_none() => period = Some(Period::Today),
            "--month" if period.is_none() => period = Some(Period::Month),
            "--since" if period.is_none() => {
                let date = value()?;
                if !ohmai_usage::valid_date(&date) {
                    return None;
                }
                period = Some(Period::Since(date));
            }
            "--agent" if q.agent.is_none() => {
                let name = value()?;
                q.agent = Some(Agent::ALL.into_iter().find(|a| a.name() == name)?);
            }
            "--session" if q.session.is_none() => q.session = Some(value()?),
            "--project" if q.project.is_none() => {
                let path = PathBuf::from(value()?);
                let path = path
                    .canonicalize()
                    .or_else(|_| std::path::absolute(path))
                    .ok()?;
                q.project = Some(path.to_str()?.into());
            }
            "--by" if by.is_none() => {
                by = Some(match value()?.as_str() {
                    "model" => true,
                    "agent" => false,
                    _ => return None,
                })
            }
            "--json" if !json => json = true,
            _ => return None,
        }
    }
    q.by_model = by.unwrap_or(false);
    q.period = period.unwrap_or_default();
    Some((q, json))
}

fn table(report: &Report) -> String {
    fn row(out: &mut String, label: &str, t: &Totals) {
        let price = match t.cost_usd {
            Some(cost) => format!("${cost:.4}"),
            None if t.known_cost_usd > 0.0 => format!("${:.4}+", t.known_cost_usd),
            None => "unpriced".to_owned(),
        };
        writeln!(
            out,
            "{:<32} {:>14} {:>14} {:>14}",
            label.escape_debug().to_string(),
            t.tokens,
            price,
            t.unpriced_tokens
        )
        .unwrap();
    }
    let mut out = format!("Usage since {} (local time)\n", report.since);
    writeln!(
        out,
        "{:<32} {:>14} {:>14} {:>14}",
        report.group_by.to_uppercase(),
        "TOKENS",
        "EST. USD",
        "UNPRICED TOKENS"
    )
    .unwrap();
    for (name, t) in &report.groups {
        row(&mut out, name, t);
    }
    row(&mut out, "Total", &report.total);
    if report.total.unpriced_tokens > 0 {
        out.push_str("Some tokens have no known price. + marks a lower bound.\n");
    }
    if report.total.no_published_price_tokens > 0 {
        writeln!(
            out,
            "{} tokens are from models with no published price, counted as $0.",
            report.total.no_published_price_tokens
        )
        .unwrap();
    }
    out
}

pub fn run(args: impl Iterator<Item = OsString>) -> ExitCode {
    let mut args = args.peekable();
    if args.size_hint().0 == 1
        && matches!(args.peek().and_then(|a| a.to_str()), Some("--help" | "-h"))
    {
        println!("{}", super::HELP);
        return ExitCode::SUCCESS;
    }
    let Some((query, json)) = parse(args) else {
        eprintln!("Invalid usage arguments. Try 'ohmai usage --help'.");
        return ExitCode::from(2);
    };
    let Some(report) = Config::local().and_then(|config| config.usage(&query).ok()) else {
        eprintln!("ohmai: cannot read or update the local usage ledger");
        return ExitCode::FAILURE;
    };
    let text = if json {
        let Ok(mut s) = serde_json::to_string(&report) else {
            return ExitCode::FAILURE;
        };
        s.push('\n');
        s
    } else {
        table(&report)
    };
    if let Err(e) = io::stdout().lock().write_all(text.as_bytes()) {
        return if e.kind() == io::ErrorKind::BrokenPipe {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if report.partial {
        eprintln!("ohmai: incomplete usage import. Displayed totals may be missing records.");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
