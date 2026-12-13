//! Claude Code per-process status files. Ignore names and other derived content.
use crate::{Activity, Coverage, Liveness, Provider, Report, Session, Turn, process, scan};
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
    started_at: Option<u64>,
    proc_start: Option<String>,
}

pub fn scan(root: &Path) -> Report {
    scan::directory(root, Provider::Claude, "json", |file, _| {
        Some(session(read(file)?))
    })
}

fn timestamp(ms: u64) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(ms))
}

fn read(file: File) -> Option<Status> {
    let mut bytes = Vec::new();
    if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()? as u64 > MAX_BYTES {
        return None;
    }
    let record: Status = serde_json::from_slice(&bytes).ok()?;
    if !scan::valid_metadata(&record.session_id, record.cwd.as_deref()) || record.pid == Some(0) {
        return None;
    }
    Some(record)
}

fn session(record: Status) -> Session {
    let activity = match record.status.as_deref() {
        Some("busy") => Activity::Working,
        Some("idle") => Activity::Idle,
        Some("waiting") => Activity::Waiting,
        _ => Activity::Unknown,
    };
    let activity_since = record.status_updated_at.and_then(timestamp);
    Session {
        id: record.session_id,
        pid: record.pid,
        cwd: record.cwd,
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

fn file_pid(path: &Path) -> Option<u32> {
    let stem = path.file_stem()?.to_str()?;
    let pid = stem.parse::<i32>().ok()?;
    (pid > 0 && path.extension()? == "json" && stem == pid.to_string()).then_some(pid as u32)
}

fn identity(record: &Status, start: SystemTime) -> Liveness {
    let skew = Duration::from_secs(5);
    let matches = if let Some(reported) = record.proc_start.as_deref().and_then(process::start_time)
    {
        start
            .duration_since(reported)
            .or_else(|_| reported.duration_since(start))
            .unwrap()
            <= skew
    } else if let Some(began) = record.started_at.and_then(timestamp) {
        start.duration_since(began).unwrap_or_default() <= skew
    } else {
        return Liveness::Unknown;
    };
    if matches {
        Liveness::Alive
    } else {
        Liveness::Exited
    }
}

fn discover_with(root: &Path, inspect: impl FnOnce(&[u32]) -> Option<process::Starts>) -> Report {
    let mut report = Report {
        provider: Provider::Claude,
        coverage: Coverage::Complete,
        sessions: vec![],
    };
    let mut files = scan::candidates(root, &mut report, 0, |p| file_pid(p).is_some());
    if files.is_empty() {
        return report;
    }
    files.sort_unstable();
    if files.len() > 512 {
        report.coverage = Coverage::Partial;
        files.truncate(512);
    }
    let pids: Vec<_> = files.iter().map(|p| file_pid(p).unwrap()).collect();
    let starts = inspect(&pids);
    if starts.is_none() {
        report.coverage = Coverage::Partial;
    }
    for (path, pid) in files.into_iter().zip(pids) {
        if starts
            .as_ref()
            .is_some_and(|table| !table.contains_key(&pid))
        {
            continue;
        }
        let Some(record) = File::open(path)
            .ok()
            .and_then(read)
            .filter(|s| s.pid == Some(pid))
        else {
            report.coverage = Coverage::Partial;
            continue;
        };
        let live = starts
            .as_ref()
            .map_or(Liveness::Unknown, |table| identity(&record, table[&pid]));
        if live != Liveness::Exited {
            let mut row = session(record);
            row.liveness = live;
            report.sessions.push(row);
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
