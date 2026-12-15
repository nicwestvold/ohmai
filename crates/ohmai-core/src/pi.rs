//! Version 1 of the status file written by the Swift app's bundled Pi extension.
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
    v: u32,
    pid: u32,
    process_start: Option<u64>,
    started_at: Option<u64>,
    session_id: Option<String>,
    cwd: Option<PathBuf>,
    status: Option<String>,
    status_updated_at: Option<u64>,
}

fn read(file: File) -> Option<Record> {
    let s: Status = status::read(file)?;
    if s.v != 1 || s.pid == 0 || s.pid > i32::MAX as u32 {
        return None;
    }
    let id = s
        .session_id
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| format!("pid-{}", s.pid));
    if !scan::valid_metadata(&id, s.cwd.as_deref()) {
        return None;
    }
    let activity = match s.status.as_deref() {
        Some("busy") => Activity::Working,
        Some("waiting") => Activity::Waiting,
        Some("idle") => Activity::Idle,
        _ => Activity::Unknown,
    };
    let activity_since = s.status_updated_at.and_then(timestamp);
    Some(Record {
        process_start: s.process_start.and_then(timestamp),
        started_at: s.started_at.and_then(timestamp),
        session: Session {
            id,
            pid: Some(s.pid),
            cwd: s.cwd,
            background: false,
            activity,
            activity_since,
            liveness: Liveness::Unknown,
            turn: Turn::Unknown,
            last_evidence_at: activity_since,
        },
    })
}

pub fn scan(root: &Path) -> Report {
    scan::directory(root, Provider::Pi, "json", |file, _| {
        Some(read(file)?.session)
    })
}

pub fn discover(root: &Path) -> Report {
    status::discover(root, Provider::Pi, read, process::starts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Coverage;
    use std::{fs, time::Duration};

    #[test]
    fn extension_fixtures_and_unsaved_identity() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../Packages/OhmaiCore/Tests/OhmaiPiAdapterTests/Fixtures/ohmai-pi-v1");
        let dir = tempfile::tempdir().unwrap();
        for (name, expected) in [
            ("busy", Activity::Working),
            ("busy-unsaved", Activity::Working),
            ("waiting", Activity::Waiting),
            ("idle", Activity::Idle),
        ] {
            fs::copy(
                fixtures.join(format!("{name}.json")),
                dir.path().join("4242.json"),
            )
            .unwrap();
            let report = scan(dir.path());
            assert_eq!(report.coverage, Coverage::Complete);
            let row = &report.sessions[0];
            assert_eq!(row.activity, expected);
            assert_eq!(row.liveness, Liveness::Unknown);
            assert_eq!(row.turn, Turn::Unknown);
            if name == "busy-unsaved" {
                assert_eq!(row.id, "pid-4242");
            }
            assert!(!format!("{report:?}").contains(".jsonl"));
        }
        let inspect = |delta| {
            status::discover(dir.path(), Provider::Pi, read, |_| {
                Some(
                    [(
                        4242,
                        timestamp(1794689787000).unwrap() + Duration::from_secs(delta),
                    )]
                    .into(),
                )
            })
        };
        assert_eq!(inspect(0).sessions[0].liveness, Liveness::Alive);
        assert!(inspect(60).sessions.is_empty());
    }

    #[test]
    fn invalid_versions_and_unknown_states_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        for v in [1, 2] {
            fs::write(
                dir.path().join(format!("{v}.json")),
                format!(r#"{{"pid":{v},"v":{v},"status":"new","sessionFile":"SECRET"}}"#),
            )
            .unwrap();
        }
        let report = scan(dir.path());
        assert_eq!(report.coverage, Coverage::Partial);
        assert_eq!(report.sessions.len(), 1);
        assert_eq!(report.sessions[0].activity, Activity::Unknown);
        assert!(!format!("{report:?}").contains("SECRET"));
    }
}
