//! Read lifecycle events from a bounded line at a time. Never decode message bodies.
use crate::{Activity, Coverage, Liveness, Provider, Report, Session, Turn, scan};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{
    cmp::Reverse,
    collections::{BTreeSet, BinaryHeap, HashMap},
    fs::{File, Metadata as FileInfo},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

#[cfg(target_os = "macos")]
mod writers;

#[cfg(unix)]
pub(crate) mod server;
mod tail;
use tail::update;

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
    /// Set on threads Codex runs for another one, such as an auto-review. The parent's
    /// open turn already covers them, so they are never listed as sessions.
    #[serde(default)]
    parent_thread_id: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
}

#[derive(Deserialize)]
struct TurnIds<'a> {
    #[serde(borrow)]
    turn_id: Option<&'a str>,
    root_turn_id: Option<&'a str>,
    turn_attribution: Option<Attribution<'a>>,
}

#[derive(Deserialize)]
struct Attribution<'a> {
    turn_id: Option<&'a str>,
}

const MAX_OPEN: usize = 32;

pub fn scan(root: &Path) -> Report {
    scan::directory(root, Provider::Codex, "jsonl", read)
}

#[derive(Default)]
struct Rollout {
    metadata: Option<Metadata>,
    last_evidence_at: Option<SystemTime>,
    turn: Option<Turn>,
    /// When the current turn state began: the first open turn's start, or the finish.
    turn_since: Option<SystemTime>,
    open: BTreeSet<String>,
    anonymous: usize,
    incomplete: bool,
    sampled: bool,
    /// Whether a `codex` process held the rollout at the last writer sample. Kept between
    /// samples, so a finished turn needs no process scan of its own on every refresh.
    held: Option<bool>,
    boundary: u64,
    offset: u64,
}

fn read(file: File, coverage: &mut Coverage) -> Option<Session> {
    let mut state = Rollout::default();
    state.feed(file)?;
    if state.incomplete {
        *coverage = Coverage::Partial;
    }
    if state.subagent() {
        return None;
    }
    state.session(None)
}

impl Rollout {
    fn lifecycle(&mut self, payload: &str, at: Option<SystemTime>) -> Option<()> {
        let event: Event = serde_json::from_str(payload).ok()?;
        let outcome = match event.kind {
            "task_started" => Turn::Open,
            "task_complete" => Turn::Completed,
            "turn_aborted" => Turn::Interrupted,
            _ => return Some(()),
        };
        let ids: TurnIds = serde_json::from_str(payload).ok()?;
        let id = ids
            .turn_id
            .or_else(|| ids.turn_attribution?.turn_id)
            .or(ids.root_turn_id);
        if id.is_some_and(|key| !scan::valid_metadata(key, None)) {
            return None;
        }
        if outcome == Turn::Open {
            if let Some(key) = id {
                self.open.insert(key.to_owned());
            } else {
                self.anonymous += 1;
            }
            if self.open.len() + self.anonymous > MAX_OPEN {
                return None;
            }
        } else if let Some(key) = id {
            // A delayed terminal event must not close another turn or change its outcome.
            if !self.open.remove(key) && self.turn.is_some() {
                return Some(());
            }
        } else {
            self.anonymous = self.anonymous.saturating_sub(1);
        }
        if outcome == Turn::Open || (self.open.is_empty() && self.anonymous == 0) {
            if self.turn != Some(Turn::Open) || outcome != Turn::Open {
                self.turn_since = at;
            }
            self.turn = Some(outcome);
        }
        Some(())
    }

    fn feed(&mut self, data: impl Read) -> Option<()> {
        self.incomplete = false;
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
            let record: Record = match serde_json::from_slice(&line) {
                Ok(record) => record,
                Err(err) if err.is_eof() && !line.ends_with(b"\n") => {
                    // Retry from the last complete boundary. Never cache the unfinished bytes.
                    self.incomplete = true;
                    return Some(());
                }
                Err(_) => return None,
            };
            let at = match record.timestamp {
                Some(raw) => Some(humantime::parse_rfc3339(raw).ok()?),
                None => None,
            };
            self.last_evidence_at = self.last_evidence_at.max(at);
            match record.kind {
                // A spawned thread's rollout repeats its parent's `session_meta` after its
                // own, with the forked history. The first one names this file's thread.
                "session_meta" if self.metadata.is_some() => {}
                "session_meta" => {
                    let meta: Metadata = serde_json::from_str(record.payload.get()).ok()?;
                    if !scan::valid_metadata(&meta.id, meta.cwd.as_deref()) {
                        return None;
                    }
                    self.metadata = Some(meta);
                }
                "event_msg" => self.lifecycle(record.payload.get(), at)?,
                _ => {}
            }
            self.offset += count as u64;
            // A valid final record without a newline is readable, but not a safe append boundary.
            if !line.ends_with(b"\n") {
                self.offset = 0;
            }
        }
    }

    fn needs_writer(&self) -> bool {
        self.turn == Some(Turn::Open) || (self.sampled && self.turn.is_none())
    }

    fn subagent(&self) -> bool {
        self.metadata
            .as_ref()
            .is_some_and(|m| m.parent_thread_id.is_some())
    }

    /// `held`: whether a `codex` process holds the rollout for writing, when known.
    /// Codex keeps a loaded conversation's rollout open, finished turn or not, so a held
    /// rollout with no open turn is a session waiting for its next prompt, and a complete
    /// sample without a holder means the session was closed.
    fn session(&self, held: Option<bool>) -> Option<Session> {
        let meta = self.metadata.as_ref()?;
        let turn = self.turn.unwrap_or(Turn::Unknown);
        let finished = matches!(turn, Turn::Completed | Turn::Interrupted);
        Some(Session {
            id: meta.id.clone(),
            cwd: meta.cwd.clone(),
            background: false,
            pid: None,
            activity: if finished && held == Some(true) {
                Activity::Idle
            } else {
                Activity::Unknown
            },
            activity_since: self.turn.and(self.turn_since),
            last_evidence_at: self.last_evidence_at,
            liveness: match held {
                Some(true) if finished => Liveness::Alive,
                Some(false) => Liveness::Exited,
                _ => Liveness::Unknown,
            },
            turn,
        })
    }
}

const RECENT: Duration = Duration::from_secs(24 * 3600);
const MAX_FILES: usize = 64;
const BYTE_BUDGET: u64 = 64 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Reader {
    // Keep discovery gaps separate from a transient short write on a known file.
    partial_scan: bool,
    #[cfg(target_os = "macos")]
    writers: Option<writers::Writers>,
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

fn unchanged(a: &FileInfo, b: &FileInfo) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (a.ctime(), a.ctime_nsec()) != (b.ctime(), b.ctime_nsec()) {
            return false;
        }
    }
    a.len() == b.len() && a.modified().is_ok_and(|t| Some(t) == b.modified().ok())
}

impl Reader {
    // Keep one bounded process sample across notifications between health checks.
    pub(crate) fn invalidate_writers(&mut self) {
        #[cfg(target_os = "macos")]
        {
            self.writers = None;
        }
    }

    pub(crate) fn discover(&mut self, root: &Path, now: SystemTime) -> Report {
        let mut report = Report {
            provider: Provider::Codex,
            coverage: Coverage::Complete,
            sessions: vec![],
        };
        // Keep only the best candidates. A live writer gets priority even if
        // its last write predates the history window (e.g. a long approval wait).
        let mut recent = BinaryHeap::new();
        scan::visit(
            root,
            &mut report,
            4,
            |p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
            },
            |path, report| {
                let Ok((info, time)) = path
                    .symlink_metadata()
                    .and_then(|m| m.modified().map(|t| (m, t)))
                else {
                    report.coverage = Coverage::Partial;
                    return;
                };
                if !info.is_file() {
                    report.coverage = Coverage::Partial;
                    return;
                }
                #[cfg(target_os = "macos")]
                let holds = self
                    .writers
                    .get_or_insert_with(writers::Writers::scan)
                    .holds(&info);
                #[cfg(not(target_os = "macos"))]
                let holds = None;
                let held = holds == Some(true);
                if held || now.duration_since(time).unwrap_or_default() <= RECENT {
                    recent.push(Reverse((held, time, path, holds == Some(false))));
                    // The oldest unheld rollout goes first. One a complete writer check
                    // found unheld was closed, so dropping it hides no session. Spawned
                    // threads fill the window fast: each is a rollout of its own.
                    if recent.len() > MAX_FILES
                        && recent.pop().is_some_and(|Reverse((.., closed))| !closed)
                    {
                        report.coverage = Coverage::Partial;
                    }
                }
            },
        );
        let mut remaining = BYTE_BUDGET;
        let mut previous = std::mem::take(&mut self.files);
        // A held rollout stays listed past the history window: its session is still
        // open, even if it has been idle for days.
        for Reverse((_, _, path, _)) in recent.into_sorted_vec() {
            let Some((metadata, state)) = update(&path, previous.remove(&path), &mut remaining)
            else {
                report.coverage = Coverage::Partial;
                continue;
            };
            if state.metadata.is_none() {
                report.coverage = Coverage::Partial;
                continue;
            }
            self.files.insert(path, (metadata, state));
        }
        self.partial_scan = report.coverage == Coverage::Partial;
        self.summarize(report)
    }

    /// Some native notifications arrive only after a long-lived writer closes.
    /// Check just the cached files on a health tick, without opening unchanged ones.
    pub(crate) fn check_cached(&self, changed: &mut Vec<PathBuf>) {
        for (path, (previous, _)) in &self.files {
            if path.symlink_metadata().is_ok_and(|info| {
                info.is_file()
                    && (!cfg!(unix) || same_file(previous, &info))
                    && unchanged(previous, &info)
            }) {
                continue;
            }
            if !changed.contains(path) {
                changed.push(path.clone());
            }
        }
    }

    /// The common append case needs no archive walk. Discovery handles additions,
    /// deletions and notifications outside the known file set.
    pub(crate) fn refresh(&mut self, root: &Path, now: SystemTime, paths: &[PathBuf]) -> Report {
        let paths = paths.iter().filter(|p| p.starts_with(root));
        if paths
            .clone()
            .any(|p| !self.files.contains_key(p) || p.is_symlink() || !p.is_file())
        {
            return self.discover(root, now);
        }
        let mut budget = BYTE_BUDGET;
        let mut report = Report {
            provider: Provider::Codex,
            coverage: if self.partial_scan {
                Coverage::Partial
            } else {
                Coverage::Complete
            },
            sessions: vec![],
        };
        for path in paths {
            if let Some(previous) = self.files.remove(path) {
                match update(path, Some(previous), &mut budget) {
                    Some((info, state)) if state.metadata.is_some() => {
                        self.files.insert(path.clone(), (info, state));
                    }
                    _ => {
                        report.coverage = Coverage::Partial;
                    }
                }
            }
        }
        self.partial_scan = report.coverage == Coverage::Partial;
        self.summarize(report)
    }

    fn summarize(&mut self, mut report: Report) -> Report {
        // Open turns need a fresh sample for their pid. Finished turns reuse the last one
        // until discovery, which samples anyway, so telling an idle session from a closed
        // one adds no process scans.
        #[cfg(target_os = "macos")]
        {
            let open = self
                .files
                .values()
                .any(|(_, s)| s.metadata.is_some() && !s.subagent() && s.needs_writer());
            if self.writers.is_some() || open {
                let writers = self.writers.get_or_insert_with(writers::Writers::scan);
                writers.restrict(self.files.values().map(|(info, _)| info));
                for (info, state) in self.files.values_mut() {
                    state.held = writers.holds(info);
                }
            }
        }
        let mut latest = std::collections::BTreeMap::new();
        for (path, (info, state)) in &self.files {
            let Some(meta) = &state.metadata else {
                continue;
            };
            if state.subagent() {
                continue;
            }
            // A sampled tail that shows the latest turn starting or ending is evidence
            // enough. A misread there can only miss work, which lets the Mac sleep.
            if state.incomplete || (state.sampled && state.turn.is_none()) {
                report.coverage = Coverage::Partial;
            }
            let key = (state.last_evidence_at, info.modified().ok(), path);
            let best = latest.entry(&meta.id).or_insert((key, state, info));
            if key > best.0 {
                *best = (key, state, info);
            }
        }
        report.sessions = latest
            .into_values()
            .filter_map(|(_, state, _info)| {
                let session = state.session(state.held)?;
                #[cfg(target_os = "macos")]
                if state.needs_writer()
                    && let Some(pid) = self.writers.as_ref().and_then(|w| w.get(_info))
                {
                    return Some(Session {
                        pid: Some(pid),
                        liveness: Liveness::Alive,
                        ..session
                    });
                }
                Some(session)
            })
            .collect();
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};
    const OPEN: &str = r#"{"type":"session_meta","payload":{"id":"a"}}
{"type":"event_msg","payload":{"type":"task_started"}}
"#;

    #[test]
    fn catch_missed_writes_without_a_notification_or_archive_walk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-a.jsonl");
        fs::write(&path, OPEN).unwrap();
        let mut reader = Reader::default();
        let now = SystemTime::now();
        reader.discover(dir.path(), now);
        let mut changed = Vec::new();
        reader.check_cached(&mut changed);
        assert!(changed.is_empty());
        let mut writer = File::options().append(true).open(&path).unwrap();
        writer
            .write_all(br#"{"type":"event_msg","payload":{"type":"turn_aborted"}}"#)
            .unwrap();
        reader.check_cached(&mut changed);
        reader.check_cached(&mut changed);
        assert_eq!(changed, [path]);
        let report = reader.refresh(dir.path(), now, &changed);
        assert_eq!(report.sessions[0].turn, Turn::Interrupted);
    }

    #[test]
    fn retry_only_the_unfinished_record_and_recover_coverage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-a.jsonl");
        let end = r#"{"type":"event_msg","payload":{"type":"task_complete"}}"#;
        fs::write(&path, format!("{OPEN}{}", &end[..23])).unwrap();
        let mut reader = Reader::default();
        let now = SystemTime::now();
        let report = reader.discover(dir.path(), now);
        assert_eq!(report.coverage, Coverage::Partial);
        assert_eq!(report.sessions[0].turn, Turn::Open);
        assert_eq!(reader.files[&path].1.offset, OPEN.len() as u64);
        let mut output = File::options().append(true).open(&path).unwrap();
        writeln!(output, "{}", &end[23..]).unwrap();
        let report = reader.refresh(dir.path(), now, &[path, dir.path().with_extension("other")]);
        assert_eq!(report.coverage, Coverage::Complete);
        assert_eq!(report.sessions[0].turn, Turn::Completed);
    }

    #[test]
    fn limit_simultaneous_turns_and_id_size() {
        let mut state = Rollout::default();
        for n in 0..=MAX_OPEN {
            let event = format!(r#"{{"type":"task_started","turn_id":"{n}"}}"#);
            assert_eq!(state.lifecycle(&event, None).is_some(), n < MAX_OPEN);
        }
        let event = format!(
            r#"{{"type":"task_started","turn_id":"{}"}}"#,
            "a".repeat(257)
        );
        assert!(Rollout::default().lifecycle(&event, None).is_none());
    }

    #[test]
    fn appends_use_only_new_bytes_and_replacements_reset_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-a.jsonl");
        fs::write(&path, OPEN).unwrap();
        let mut initial_budget = BYTE_BUDGET;
        let first = update(&path, None, &mut initial_budget).unwrap();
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
        assert!(BYTE_BUDGET - budget <= end.len() as u64 + 512);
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
        // No process holds these, so on macOS the dropped one is known closed.
        let dropped = if cfg!(target_os = "macos") {
            Coverage::Complete
        } else {
            Coverage::Partial
        };
        assert_eq!(report.coverage, dropped);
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

    fn rollout(lines: &str) -> Rollout {
        let mut state = Rollout::default();
        state.feed(lines.as_bytes()).unwrap();
        state
    }

    const META: &str =
        r#"{"timestamp":"2026-12-14T10:00:00Z","type":"session_meta","payload":{"id":"a"}}"#;
    const STARTED: &str = r#"{"timestamp":"2026-12-14T10:01:00Z","type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}}"#;
    const DONE: &str = r#"{"timestamp":"2026-12-14T10:05:00Z","type":"event_msg","payload":{"type":"task_complete","turn_id":"t1"}}"#;

    fn at(raw: &str) -> Option<SystemTime> {
        Some(humantime::parse_rfc3339(raw).unwrap())
    }

    #[test]
    fn a_held_finished_rollout_is_idle_and_an_unheld_one_closed() {
        let state = rollout(&format!("{META}\n{STARTED}\n{DONE}\n"));
        let open = state.session(Some(true)).unwrap();
        assert_eq!(open.activity, Activity::Idle);
        assert_eq!(open.liveness, Liveness::Alive);
        assert_eq!(open.activity_since, at("2026-12-14T10:05:00Z"));
        let closed = state.session(Some(false)).unwrap();
        assert_eq!(closed.activity, Activity::Unknown);
        assert_eq!(closed.liveness, Liveness::Exited);
        // A sample cut short, or no sample at all, proves nothing.
        let unknown = state.session(None).unwrap();
        assert_eq!(unknown.liveness, Liveness::Unknown);
        assert_eq!(unknown.activity, Activity::Unknown);
    }

    #[test]
    fn an_open_turn_reports_its_start_through_later_turns() {
        let second = r#"{"timestamp":"2026-12-14T10:02:00Z","type":"event_msg","payload":{"type":"task_started","turn_id":"t2"}}"#;
        let state = rollout(&format!("{META}\n{STARTED}\n{second}\n"));
        let row = state.session(Some(true)).unwrap();
        assert_eq!(row.turn, Turn::Open);
        assert_eq!(row.activity_since, at("2026-12-14T10:01:00Z"));
        // An open turn's liveness comes from its writer's pid, not from `held` alone.
        assert_eq!(row.liveness, Liveness::Unknown);
        assert_eq!(
            state.session(Some(false)).unwrap().liveness,
            Liveness::Exited
        );
    }

    #[test]
    fn threads_run_for_another_thread_are_not_sessions() {
        let review = r#"{"timestamp":"2026-12-14T10:00:00Z","type":"session_meta","payload":{"id":"r","parent_thread_id":"a","source":{"subagent":{"other":"guardian"}}}}"#;
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("rollout-r.jsonl"),
            format!("{review}\n{STARTED}\n"),
        )
        .unwrap();
        fs::write(
            dir.path().join("rollout-a.jsonl"),
            format!("{META}\n{STARTED}\n"),
        )
        .unwrap();
        let ids: Vec<_> = scan(dir.path())
            .sessions
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(ids, ["a"]);
        let mut reader = Reader::default();
        let now = SystemTime::now();
        let ids: Vec<_> = reader
            .discover(dir.path(), now)
            .sessions
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(ids, ["a"]);
        // Codex 0.179 spawned threads repeat the parent's metadata after their own.
        let parent = r#"{"timestamp":"2026-12-14T10:00:00Z","type":"session_meta","payload":{"id":"a","parent_thread_id":null}}"#;
        let spawned = r#"{"timestamp":"2026-12-14T10:00:00Z","type":"session_meta","payload":{"id":"s","parent_thread_id":"a","source":{"subagent":{"thread_spawn":{"parent_thread_id":"a","depth":1}}}}}"#;
        fs::write(
            dir.path().join("rollout-s.jsonl"),
            format!("{spawned}\n{parent}\n{STARTED}\n{DONE}\n"),
        )
        .unwrap();
        let report = Reader::default().discover(dir.path(), now);
        assert_eq!(report.coverage, Coverage::Complete);
        let ids: Vec<_> = report.sessions.into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["a"]);
        // An explicit null is not a parent.
        let plain = r#"{"type":"session_meta","payload":{"id":"n","parent_thread_id":null}}"#;
        assert!(!rollout(&format!("{plain}\n")).subagent());
    }
}
