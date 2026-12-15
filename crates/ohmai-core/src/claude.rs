//! Claude Code per-process status files. Ignore names and other derived content.
use crate::{
    Activity, Liveness, Provider, Report, Session, Turn, process, scan,
    status::{self, Record, timestamp},
};
use serde::Deserialize;
use std::{
    fs::File,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    session_id: String,
    pid: Option<u32>,
    cwd: Option<PathBuf>,
    status: Option<String>,
    status_updated_at: Option<u64>,
    updated_at: Option<u64>,
    started_at: Option<u64>,
    proc_start: Option<String>,
    /// `interactive`, or `bg` for a session run by Claude's background daemon (2.1.346+).
    kind: Option<String>,
}

pub fn scan(root: &Path) -> Report {
    scan::directory(root, Provider::Claude, "json", |file, _| {
        Some(read(file)?.session)
    })
}

fn read(file: File) -> Option<Record> {
    let record: Status = status::read(file)?;
    if !scan::valid_metadata(&record.session_id, record.cwd.as_deref()) || record.pid == Some(0) {
        return None;
    }
    Some(Record {
        process_start: record.proc_start.as_deref().and_then(process::start_time),
        started_at: record.started_at.and_then(timestamp),
        session: session(record),
    })
}

fn session(record: Status) -> Session {
    let activity = match record.status.as_deref() {
        // 2.1.346+ reports `shell` while a command it started is running: still working.
        Some("busy" | "shell") => Activity::Working,
        Some("idle") => Activity::Idle,
        Some("waiting") => Activity::Waiting,
        _ => Activity::Unknown,
    };
    let activity_since = record.status_updated_at.and_then(timestamp);
    Session {
        id: record.session_id,
        pid: record.pid,
        cwd: record.cwd,
        background: record.kind.as_deref() == Some("bg"),
        activity,
        activity_since,
        last_evidence_at: record.updated_at.and_then(timestamp).max(activity_since),
        liveness: Liveness::Unknown,
        turn: Turn::Unknown,
    }
}

pub fn discover(root: &Path) -> Report {
    discover_with(root, process::starts)
}

fn discover_with(root: &Path, inspect: impl FnOnce(&[u32]) -> Option<process::Starts>) -> Report {
    status::discover(root, Provider::Claude, read, inspect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Coverage;
    use std::{fs, time::Duration};

    #[test]
    fn excludes_exited_and_reused_pids_and_retains_a_resumed_wait() {
        let dir = tempfile::tempdir().unwrap();
        for pid in [10, 11, 12] {
            fs::write(dir.path().join(format!("{pid}.json")), format!(
                r#"{{"pid":{pid},"sessionId":"same","status":"waiting","statusUpdatedAt":1000,"startedAt":3000}}"#
            )).unwrap();
        }
        fs::write(dir.path().join("junk.json"), "invalid").unwrap();
        let report = discover_with(dir.path(), |pids| {
            assert_eq!(pids, [10, 11, 12]);
            Some(
                [
                    (11, timestamp(30000).unwrap()),
                    (12, timestamp(2000).unwrap()),
                ]
                .into(),
            )
        });
        assert_eq!(report.coverage, Coverage::Complete);
        assert_eq!(report.sessions.len(), 1);
        let row = &report.sessions[0];
        assert_eq!(row.pid, Some(12));
        assert_eq!(row.liveness, Liveness::Alive);
        assert_eq!(row.activity, Activity::Waiting);
        assert_eq!(row.activity_since, timestamp(1000));
    }

    #[test]
    fn process_identity_and_inspection_failure_are_distinct() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("42.json"),
            r#"{"pid":42,"sessionId":"test","procStart":"Sat Nov 14 20:56:27 2026"}"#,
        )
        .unwrap();
        let failed = discover_with(dir.path(), |_| None);
        assert_eq!(failed.coverage, Coverage::Partial);
        assert_eq!(failed.sessions[0].liveness, Liveness::Unknown);
        let inspect = |start| discover_with(dir.path(), |_| Some([(42, start)].into()));
        let start = humantime::parse_rfc3339("2026-11-14T20:56:27Z").unwrap();
        assert_eq!(inspect(start).sessions[0].liveness, Liveness::Alive);
        assert!(inspect(start - Duration::from_secs(10)).sessions.is_empty());
        fs::write(
            dir.path().join("42.json"),
            r#"{"pid":42,"sessionId":"test"}"#,
        )
        .unwrap();
        assert_eq!(inspect(start).sessions[0].liveness, Liveness::Unknown);
    }
}
