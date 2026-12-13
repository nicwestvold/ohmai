//! Read lifecycle events from a bounded line at a time. Never decode message bodies.
use crate::{Activity, Liveness, Provider, Report, Session, Turn, scan};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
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

fn read(file: File) -> Option<Session> {
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut metadata = None;
    let mut last_evidence_at = None;
    let mut turn = Turn::Unknown;
    let mut open = 0usize;
    loop {
        line.clear();
        let count = reader
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)
            .ok()?;
        if count == 0 {
            break;
        }
        // A corrupt or oversized line could hide a transition. Discard this file
        // rather than presenting an earlier turn state as the latest one.
        if count as u64 > MAX_LINE {
            return None;
        }
        let record: Record = serde_json::from_slice(&line).ok()?;
        if let Some(raw) = record.timestamp {
            last_evidence_at = last_evidence_at.max(Some(humantime::parse_rfc3339(raw).ok()?));
        }
        match record.kind {
            "session_meta" => {
                let meta: Metadata = serde_json::from_str(record.payload.get()).ok()?;
                if meta.id.trim().is_empty() || metadata.is_some() {
                    return None;
                }
                metadata = Some(meta);
            }
            "event_msg" => {
                let event: Event = serde_json::from_str(record.payload.get()).ok()?;
                match event.kind {
                    "task_started" => {
                        open += 1;
                        turn = Turn::Open;
                    }
                    "task_complete" | "turn_aborted" => {
                        open = open.saturating_sub(1);
                        if open == 0 {
                            turn = if event.kind == "task_complete" {
                                Turn::Completed
                            } else {
                                Turn::Interrupted
                            };
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let meta = metadata?;
    Some(Session {
        id: meta.id,
        cwd: meta.cwd,
        pid: None,
        activity: Activity::Unknown,
        activity_since: None,
        last_evidence_at,
        liveness: Liveness::Unknown,
        turn,
    })
}
