//! Claude Code per-process status files. Ignore names and other derived content.
use crate::{Activity, Liveness, Provider, Report, Session, Turn, scan};
use serde::Deserialize;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const MAX_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    session_id: String,
    pid: Option<u32>,
    cwd: Option<PathBuf>,
    status: Option<String>,
    status_updated_at: Option<u64>,
    updated_at: Option<u64>,
}

pub fn scan(root: &Path) -> Report {
    scan::directory(root, Provider::Claude, "json", read)
}

fn timestamp(ms: u64) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(ms))
}

fn read(file: File) -> Option<Session> {
    let mut bytes = Vec::new();
    if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()? as u64 > MAX_BYTES {
        return None;
    }
    let record: Status = serde_json::from_slice(&bytes).ok()?;
    if record.session_id.trim().is_empty() || record.pid == Some(0) {
        return None;
    }
    let activity = match record.status.as_deref() {
        Some("busy") => Activity::Working,
        Some("idle") => Activity::Idle,
        Some("waiting") => Activity::Waiting,
        _ => Activity::Unknown,
    };
    let activity_since = record.status_updated_at.and_then(timestamp);
    Some(Session {
        id: record.session_id,
        pid: record.pid,
        cwd: record.cwd,
        activity,
        activity_since,
        last_evidence_at: record.updated_at.and_then(timestamp).max(activity_since),
        liveness: Liveness::Unknown,
        turn: Turn::Unknown,
    })
}
