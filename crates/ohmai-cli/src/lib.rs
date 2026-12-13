//! Human and versioned machine output for the same observation.
use ohmai_core::{Activity, Coverage, Liveness, Provider, Snapshot, Turn};
use serde_json::json;
use std::{fmt::Write, time::SystemTime};

fn provider(value: Provider) -> &'static str {
    match value {
        Provider::Claude => "claude",
        Provider::Codex => "codex",
    }
}

fn coverage(value: Coverage) -> &'static str {
    match value {
        Coverage::Complete => "complete",
        Coverage::Partial => "partial",
        Coverage::Unavailable => "unavailable",
    }
}

fn activity(value: Activity) -> &'static str {
    match value {
        Activity::Working => "working",
        Activity::Waiting => "waiting",
        Activity::Idle => "idle",
        Activity::Unknown => "unknown",
    }
}

fn turn(value: Turn) -> &'static str {
    match value {
        Turn::Open => "open",
        Turn::Completed => "completed",
        Turn::Interrupted => "interrupted",
        Turn::Unknown => "unknown",
    }
}

fn millis(time: SystemTime) -> i128 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i128,
        Err(e) => -(e.duration().as_millis() as i128),
    }
}

pub fn render(snapshot: &Snapshot, json: bool) -> Result<String, String> {
    let mut ordered = snapshot.clone();
    ordered.reports.sort_by_key(|r| provider(r.provider));
    for report in &mut ordered.reports {
        report
            .sessions
            .sort_by(|a, b| (&a.id, a.pid).cmp(&(&b.id, b.pid)));
    }
    if json {
        machine(&ordered)
    } else {
        Ok(table(&ordered))
    }
}

fn machine(snapshot: &Snapshot) -> Result<String, String> {
    let mut reports = Vec::new();
    for report in &snapshot.reports {
        let mut sessions = Vec::new();
        for row in &report.sessions {
            let liveness = match row.liveness {
                Liveness::Alive => "alive",
                Liveness::Exited => "exited",
                Liveness::Unknown => "unknown",
            };
            let cwd = row
                .cwd
                .as_deref()
                .map(|p| p.to_str().ok_or("Invalid UTF-8 in project path"))
                .transpose()?;
            sessions.push(json!({
                "id": row.id, "pid": row.pid, "cwd": cwd,
                "activity": activity(row.activity), "turn": turn(row.turn), "liveness": liveness,
                "activity_since_ms": row.activity_since.map(millis),
                "last_evidence_at_ms": row.last_evidence_at.map(millis),
            }));
        }
        reports.push(json!({
            "provider": provider(report.provider), "coverage": coverage(report.coverage),
            "sessions": sessions,
        }));
    }
    Ok(
        json!({"version": 1, "observed_at_ms": millis(snapshot.observed_at), "reports": reports})
            .to_string(),
    )
}

fn table(snapshot: &Snapshot) -> String {
    let mut output = String::new();
    for report in &snapshot.reports {
        let name = provider(report.provider);
        if report.coverage != Coverage::Complete || report.sessions.is_empty() {
            let status = match report.coverage {
                Coverage::Complete => "no sessions",
                other => coverage(other),
            };
            writeln!(output, "{name}: {status}").unwrap();
        }
    }
    if snapshot.reports.iter().all(|r| r.sessions.is_empty()) {
        output.pop();
        return output;
    }
    write!(
        output,
        "{:<8} {:<9} {:<12} {:<8} {:<36} PROJECT",
        "PROVIDER", "ACTIVITY", "TURN", "PID", "SESSION"
    )
    .unwrap();
    for report in &snapshot.reports {
        for row in &report.sessions {
            let cwd = row
                .cwd
                .as_deref()
                .map(|p| p.to_string_lossy())
                .unwrap_or("-".into());
            let pid = row.pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into());
            let id = row.id.escape_debug().to_string();
            write!(
                output,
                "\n{:<8} {:<9} {:<12} {:<8} {:<36} {}",
                provider(report.provider),
                activity(row.activity),
                turn(row.turn),
                pid,
                id,
                cwd.escape_debug()
            )
            .unwrap();
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use ohmai_core::{Report, Session};
    use std::time::{Duration, UNIX_EPOCH};

    fn session(id: &str, activity: Activity, turn: Turn) -> Session {
        Session {
            id: id.into(),
            pid: None,
            activity,
            turn,
            cwd: Some("/same/project".into()),
            liveness: Liveness::Unknown,
            activity_since: None,
            last_evidence_at: Some(UNIX_EPOCH),
        }
    }

    #[test]
    fn five_sessions_keep_distinct_ids_and_old_evidence() {
        let mut snapshot = Snapshot {
            observed_at: UNIX_EPOCH + Duration::from_secs(7200),
            reports: vec![
                Report {
                    provider: Provider::Codex,
                    coverage: Coverage::Partial,
                    sessions: vec![
                        session("d", Activity::Unknown, Turn::Open),
                        session("c", Activity::Unknown, Turn::Completed),
                    ],
                },
                Report {
                    provider: Provider::Claude,
                    coverage: Coverage::Complete,
                    sessions: vec![
                        session("identical-prefix-B", Activity::Working, Turn::Unknown),
                        session("identical-prefix-A", Activity::Waiting, Turn::Unknown),
                        session("e\n\x1b[31m", Activity::Idle, Turn::Unknown),
                    ],
                },
            ],
        };
        let text = render(&snapshot, false).unwrap();
        assert!(text.contains("codex: partial"));
        assert!(!text.contains('\x1b'));
        assert_eq!(text.lines().count(), 7);
        assert_eq!(text.matches("/same/project").count(), 5);
        let row = text.lines().find(|line| line.contains("waiting")).unwrap();
        assert!(row.contains("identical-prefix-A"));
        assert!(text.contains("identical-prefix-B"));
        let data = render(&snapshot, true).unwrap();
        let value: serde_json::Value = serde_json::from_str(&data).unwrap();
        let open = &value["reports"][1]["sessions"][1];
        assert_eq!(open["turn"], "open");
        assert_eq!(open["last_evidence_at_ms"], 0);
        assert_eq!(value["observed_at_ms"], 7200000);
        snapshot.reports.reverse();
        snapshot.reports[0].sessions.reverse();
        assert_eq!(render(&snapshot, true).unwrap(), data);
        assert_eq!(render(&snapshot, false).unwrap(), text);
    }
}
