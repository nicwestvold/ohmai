//! Read lifecycle events from a bounded line at a time. Never decode message bodies.
use crate::{Activity, Coverage, Liveness, Provider, Report, Session, Turn, scan};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{
    collections::HashMap,
    fs::{File, Metadata as FileInfo},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const MAX_LINE: u64 = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct Record<'a> {
    timestamp: Option<&'a str>,
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    payload: &'a RawValue,
}

#[derive(Deserialize)]
struct Metadata {
    id: String,
    cwd: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
}

pub fn scan(root: &Path) -> Report {
    scan::directory(root, Provider::Codex, "jsonl", read)
}

#[derive(Default)]
struct Rollout {
    metadata: Option<Metadata>,
    last_evidence_at: Option<SystemTime>,
    turn: Option<Turn>,
    open: usize,
    offset: u64,
}

fn read(file: File) -> Option<Session> {
    let mut state = Rollout::default();
    state.feed(file)?;
    state.session()
}

impl Rollout {
    fn feed(&mut self, data: impl Read) -> Option<()> {
        let mut reader = BufReader::new(data);
        let mut line = Vec::new();
        loop {
            line.clear();
            let count = reader
                .by_ref()
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut line)
                .ok()?;
            if count == 0 {
                return Some(());
            }
            if count as u64 > MAX_LINE {
                return None;
            }
            let record: Record = serde_json::from_slice(&line).ok()?;
            if let Some(raw) = record.timestamp {
                self.last_evidence_at = self
                    .last_evidence_at
                    .max(Some(humantime::parse_rfc3339(raw).ok()?));
            }
            match record.kind {
                "session_meta" => {
                    let meta: Metadata = serde_json::from_str(record.payload.get()).ok()?;
                    if !scan::valid_metadata(&meta.id, meta.cwd.as_deref())
                        || self.metadata.is_some()
                    {
                        return None;
                    }
                    self.metadata = Some(meta);
                }
                "event_msg" => {
                    let event: Event = serde_json::from_str(record.payload.get()).ok()?;
                    match event.kind {
                        "task_started" => {
                            self.open += 1;
                            self.turn = Some(Turn::Open);
                        }
                        "task_complete" | "turn_aborted" => {
                            self.open = self.open.saturating_sub(1);
                            if self.open == 0 {
                                self.turn = Some(if event.kind == "task_complete" {
                                    Turn::Completed
                                } else {
                                    Turn::Interrupted
                                });
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            self.offset += count as u64;
            // A valid final record without a newline is readable, but not a safe append boundary.
            if !line.ends_with(b"\n") {
                self.offset = 0;
            }
        }
    }

    fn session(&self) -> Option<Session> {
        let meta = self.metadata.as_ref()?;
        Some(Session {
            id: meta.id.clone(),
            cwd: meta.cwd.clone(),
            pid: None,
            activity: Activity::Unknown,
            activity_since: None,
            last_evidence_at: self.last_evidence_at,
            liveness: Liveness::Unknown,
            turn: self.turn.unwrap_or(Turn::Unknown),
        })
    }
}

const RECENT: Duration = Duration::from_secs(24 * 3600);
const MAX_FILES: usize = 64;
const BYTE_BUDGET: u64 = 64 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Reader {
    // Keep only metadata and lifecycle counters between scans, never raw JSONL.
    files: HashMap<PathBuf, (FileInfo, Rollout)>,
}

#[cfg(unix)]
fn same_file(a: &FileInfo, b: &FileInfo) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

#[cfg(not(unix))]
fn same_file(_: &FileInfo, _: &FileInfo) -> bool {
    false
}

impl Reader {
    pub(crate) fn discover(&mut self, root: &Path, now: SystemTime) -> Report {
        let mut report = Report {
            provider: Provider::Codex,
            coverage: Coverage::Complete,
            sessions: vec![],
        };
        let paths = scan::candidates(root, &mut report, 4, |p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
        });
        let mut recent = Vec::new();
        for path in paths {
            match path.metadata().and_then(|m| m.modified()) {
                Ok(time) if now.duration_since(time).unwrap_or_default() <= RECENT => {
                    recent.push((time, path))
                }
                Ok(_) => {}
                Err(_) => report.coverage = Coverage::Partial,
            }
        }
        recent.sort_unstable_by(|a, b| b.cmp(a));
        if recent.len() > MAX_FILES {
            report.coverage = Coverage::Partial;
        }
        let mut remaining = BYTE_BUDGET;
        let mut previous = std::mem::take(&mut self.files);
        let mut latest = HashMap::<String, Session>::new();
        for (_, path) in recent.into_iter().take(MAX_FILES) {
            let Some((metadata, state)) = update(&path, previous.remove(&path), &mut remaining)
            else {
                report.coverage = Coverage::Partial;
                continue;
            };
            let Some(row) = state.session() else {
                report.coverage = Coverage::Partial;
                continue;
            };
            self.files.insert(path, (metadata, state));
            let entry = latest.entry(row.id.clone()).or_insert_with(|| row.clone());
            if row.last_evidence_at > entry.last_evidence_at {
                *entry = row;
            }
        }
        report.sessions = latest.into_values().collect();
        report.sessions.sort_by(|a, b| a.id.cmp(&b.id));
        report
    }
}

fn update(
    path: &Path,
    previous: Option<(FileInfo, Rollout)>,
    remaining: &mut u64,
) -> Option<(FileInfo, Rollout)> {
    let mut file = File::open(path).ok()?;
    let info = file.metadata().ok()?;
    let mut state = Rollout::default();
    if let Some((old, cached)) = previous.filter(|(old, _)| same_file(old, &info)) {
        if old.len() == info.len() && old.modified().ok()? == info.modified().ok()? {
            return Some((info, cached));
        }
        if info.len() > old.len() && cached.offset == old.len() {
            state = cached;
        }
    }
    let bytes = info.len().checked_sub(state.offset)?;
    *remaining = remaining.checked_sub(bytes)?;
    file.seek(SeekFrom::Start(state.offset)).ok()?;
    let mut limited = file.take(bytes);
    state.feed(&mut limited)?;
    (limited.limit() == 0).then_some((info, state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};
    const OPEN: &str = r#"{"type":"session_meta","payload":{"id":"a"}}
{"type":"event_msg","payload":{"type":"task_started"}}
"#;

    #[test]
    fn appends_use_only_new_bytes_and_replacements_reset_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-a.jsonl");
        fs::write(&path, OPEN).unwrap();
        let first = update(&path, None, &mut BYTE_BUDGET.clone()).unwrap();
        let end = r#"{"type":"event_msg","payload":{"type":"task_complete"}}"#;
        File::options()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(end.as_bytes())
            .unwrap();
        let mut budget = BYTE_BUDGET;
        let next = update(&path, Some(first), &mut budget).unwrap();
        #[cfg(unix)]
        assert_eq!(budget, BYTE_BUDGET - end.len() as u64);
        assert_eq!(next.1.turn, Some(Turn::Completed));
        fs::write(&path, OPEN).unwrap();
        assert_eq!(
            update(&path, Some(next), &mut budget).unwrap().1.turn,
            Some(Turn::Open)
        );
    }

    #[test]
    fn discovery_bounds_history_and_releases_deleted_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let nested = root.join("2026/12/12");
        fs::create_dir_all(&nested).unwrap();
        for n in 0..=MAX_FILES {
            fs::write(nested.join(format!("rollout-{n}.jsonl")), OPEN).unwrap();
        }
        let mut reader = Reader::default();
        let now = SystemTime::now();
        let report = reader.discover(root, now);
        assert_eq!(report.coverage, Coverage::Partial);
        assert_eq!(reader.files.len(), MAX_FILES);
        assert_eq!(report.sessions.len(), 1);
        assert!(
            reader
                .discover(root, now + RECENT + Duration::from_secs(1))
                .sessions
                .is_empty()
        );
        assert!(reader.files.is_empty());
        reader.discover(root, now);
        fs::remove_dir_all(&nested).unwrap();
        assert_eq!(reader.discover(root, now).coverage, Coverage::Complete);
        assert!(reader.files.is_empty());
    }
}
