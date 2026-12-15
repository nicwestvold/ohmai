use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Codex,
    Pi,
}

/// Coverage of the requested scan. An unreadable source differs from an empty one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    Complete,
    Partial,
    Unavailable,
    /// Default provider directory does not exist.
    Absent,
}

/// Activity reported by the provider, independent of local process checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Working,
    Waiting,
    Idle,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    Alive,
    Exited,
    Unknown,
}

/// Last known turn state. Completion says nothing about the user's broader task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Open,
    Completed,
    Interrupted,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// Provider-scoped conversation identifier. A resume can change the PID.
    pub id: String,
    pub pid: Option<u32>,
    pub cwd: Option<PathBuf>,
    /// Runs with no terminal of its own (Claude's `claude --bg`), so nothing shows it.
    pub background: bool,
    pub activity: Activity,
    pub liveness: Liveness,
    pub turn: Turn,
    pub activity_since: Option<SystemTime>,
    /// Timestamp of the source evidence, never refreshed merely by reading it.
    pub last_evidence_at: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub provider: Provider,
    pub coverage: Coverage,
    pub sessions: Vec<Session>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub mode: Mode,
    pub observed_at: SystemTime,
    /// Include every requested provider, even when its scan failed.
    pub reports: Vec<Report>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Live,
    Replay,
}

/// Age of the last provider evidence. Stale evidence alone never ends a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Recent,
    Stale,
    Unknown,
}

impl Session {
    pub fn freshness(&self, now: SystemTime) -> Freshness {
        match self
            .last_evidence_at
            .and_then(|t| now.duration_since(t).ok())
        {
            Some(age) if age.as_secs() >= 3600 => Freshness::Stale,
            Some(_) => Freshness::Recent,
            None => Freshness::Unknown,
        }
    }
}
