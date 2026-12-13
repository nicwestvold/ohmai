//! Local usage accounting. Session discovery never opens this ledger.
mod ledger;
mod parser;
mod report;
mod watch;

pub use report::{Period, Query, Report, Totals};
use std::{env, path::PathBuf, time::SystemTime};
pub use watch::{Collector, collect};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Agent {
    Claude,
    Codex,
    Pi,
}

impl Agent {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Pi];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Pi => "pi",
        }
    }
}

#[derive(Clone)]
struct Source {
    agent: Agent,
    root: PathBuf,
    standard: bool,
}

pub struct Config {
    db: PathBuf,
    app: PathBuf,
    sources: Vec<Source>,
}

impl Config {
    pub fn local() -> Option<Self> {
        let home = env::home_dir()?;
        let mut config = Self::home(home);
        for source in &mut config.sources {
            let (variable, suffix) = match source.agent {
                Agent::Claude => ("CLAUDE_CONFIG_DIR", "projects"),
                Agent::Codex => ("CODEX_HOME", "sessions"),
                Agent::Pi => ("PI_CODING_AGENT_DIR", "sessions"),
            };
            if let Some(dir) = env::var_os(variable).filter(|d| !d.is_empty()) {
                let path = std::path::absolute(PathBuf::from(dir).join(suffix)).ok()?;
                source.standard = source.root == path;
                source.root = path;
            }
        }
        Some(config)
    }

    fn home(home: PathBuf) -> Self {
        let app = home.join("Library/Application Support/ohmai/ledger.sqlite");
        let db = home.join(".local/share/ohmai/usage.sqlite");
        let sources = [
            (Agent::Claude, ".claude/projects"),
            (Agent::Codex, ".codex/sessions"),
            (Agent::Pi, ".pi/agent/sessions"),
        ]
        .into_iter()
        .map(|(agent, path)| Source {
            agent,
            root: home.join(path),
            standard: true,
        })
        .collect();
        Self { db, app, sources }
    }

    pub fn usage(&self, query: &Query) -> Result<Report> {
        let mut ledger = ledger::Ledger::open(self, query.agent)?;
        let partial = ledger.backfill(&std::sync::atomic::AtomicBool::new(false));
        report::summarize(&ledger, query, SystemTime::now(), partial)
    }
}

pub fn valid_date(day: &str) -> bool {
    day.len() == 10 && humantime::parse_rfc3339(&format!("{day}T00:00:00Z")).is_ok()
}
