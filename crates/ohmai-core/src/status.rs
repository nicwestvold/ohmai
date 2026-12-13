//! Shared process identity and file limits for per-PID agent status records.
use crate::{Coverage, Liveness, Provider, Report, Session, process, scan};
use std::{
    fs::File,
    io::Read,
    path::Path,
    time::{Duration, SystemTime},
};

pub(crate) struct Record {
    pub session: Session,
    pub process_start: Option<SystemTime>,
    pub started_at: Option<SystemTime>,
}

pub(crate) fn read<T: serde::de::DeserializeOwned>(file: File) -> Option<T> {
    let mut bytes = Vec::new();
    const MAX_BYTES: u64 = 64 * 1024;
    if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()? as u64 > MAX_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn timestamp(ms: u64) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(ms))
}

fn file_pid(path: &Path) -> Option<u32> {
    let stem = path.file_stem()?.to_str()?;
    let pid = stem.parse::<i32>().ok()?;
    (pid > 0 && path.extension()? == "json" && stem == pid.to_string()).then_some(pid as u32)
}

fn identity(record: &Record, start: SystemTime) -> Liveness {
    let skew = Duration::from_secs(5);
    let matches = if let Some(reported) = record.process_start {
        start
            .duration_since(reported)
            .or_else(|_| reported.duration_since(start))
            .unwrap()
            <= skew
    } else if let Some(began) = record.started_at {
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

pub(crate) fn discover(
    root: &Path,
    provider: Provider,
    read: fn(File) -> Option<Record>,
    inspect: impl FnOnce(&[u32]) -> Option<process::Starts>,
) -> Report {
    let mut report = Report {
        provider,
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
            .filter(|s| s.session.pid == Some(pid))
        else {
            report.coverage = Coverage::Partial;
            continue;
        };
        let live = starts
            .as_ref()
            .map_or(Liveness::Unknown, |table| identity(&record, table[&pid]));
        if live != Liveness::Exited {
            let mut row = record.session;
            row.liveness = live;
            report.sessions.push(row);
        }
    }
    report
}
