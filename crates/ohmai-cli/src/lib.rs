//! Human and versioned machine output for the same observation.
use ohmai_core::{Activity, Coverage, Freshness, Liveness, Mode, Provider, Snapshot, Turn};
use serde_json::json;
use std::{fmt::Write, time::SystemTime};

fn provider(value: Provider) -> &'static str {
    match value {
        Provider::Claude => "claude",
        Provider::Codex => "codex",
        Provider::Pi => "pi",
    }
}

fn coverage(value: Coverage) -> &'static str {
    match value {
        Coverage::Complete => "complete",
        Coverage::Absent => "absent",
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

fn liveness(value: Liveness) -> &'static str {
    match value {
        Liveness::Alive => "alive",
        Liveness::Exited => "exited",
        Liveness::Unknown => "unknown",
    }
}

fn freshness(value: Freshness) -> &'static str {
    match value {
        Freshness::Recent => "recent",
        Freshness::Stale => "stale",
        Freshness::Unknown => "unknown",
    }
}

fn mode(value: Mode) -> &'static str {
    match value {
        Mode::Live => "live",
        Mode::Replay => "replay",
    }
}

fn millis(time: SystemTime) -> i128 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i128,
        Err(e) => -(e.duration().as_millis() as i128),
    }
}

pub fn render(snapshot: &Snapshot, json: bool) -> Result<String, String> {
    if json {
        Ok(machine(snapshot)?.to_string())
    } else {
        Ok(table(snapshot))
    }
}

fn ordered_reports(snapshot: &Snapshot) -> Vec<&ohmai_core::Report> {
    let mut reports: Vec<_> = snapshot.reports.iter().collect();
    reports.sort_by_key(|r| provider(r.provider));
    reports
}

fn ordered_sessions(report: &ohmai_core::Report) -> Vec<&ohmai_core::Session> {
    let mut rows: Vec<_> = report.sessions.iter().collect();
    rows.sort_by(|a, b| (&a.id, a.pid).cmp(&(&b.id, b.pid)));
    rows
}

fn machine(snapshot: &Snapshot) -> Result<serde_json::Value, String> {
    let mut reports = Vec::new();
    for report in ordered_reports(snapshot) {
        let mut sessions = Vec::new();
        for row in ordered_sessions(report) {
            let cwd = row
                .cwd
                .as_deref()
                .map(|p| p.to_str().ok_or("Invalid UTF-8 in project path"))
                .transpose()?;
            sessions.push(json!({
                "id": row.id, "pid": row.pid, "cwd": cwd, "background": row.background,
                "activity": activity(row.activity), "turn": turn(row.turn), "liveness": liveness(row.liveness), "freshness": freshness(row.freshness(snapshot.observed_at)),
                "activity_since_ms": row.activity_since.map(millis),
                "last_evidence_at_ms": row.last_evidence_at.map(millis),
            }));
        }
        let mut result =
            json!({"provider":provider(report.provider), "coverage":coverage(report.coverage)});
        result["sessions"] = serde_json::Value::Array(sessions);
        reports.push(result);
    }
    let mut result = json!({"version":1, "mode":mode(snapshot.mode), "observed_at_ms":millis(snapshot.observed_at)});
    result["reports"] = serde_json::Value::Array(reports);
    Ok(result)
}

fn table(snapshot: &Snapshot) -> String {
    let mut output = format!("{} sessions\n", mode(snapshot.mode));
    for report in ordered_reports(snapshot) {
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
        "{:<8} {:<9} {:<12} {:<8} {:<8} {:<8} {:<36} PROJECT",
        "PROVIDER", "ACTIVITY", "TURN", "PROCESS", "EVIDENCE", "PID", "SESSION"
    )
    .unwrap();
    for report in ordered_reports(snapshot) {
        for row in ordered_sessions(report) {
            let cwd = row
                .cwd
                .as_deref()
                .map(|p| p.to_string_lossy())
                .unwrap_or("-".into());
            let pid = row.pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into());
            let id = row.id.escape_debug().to_string();
            write!(
                output,
                "\n{:<8} {:<9} {:<12} {:<8} {:<8} {:<8} {:<36} {}",
                provider(report.provider),
                activity(row.activity),
                turn(row.turn),
                liveness(row.liveness),
                freshness(row.freshness(snapshot.observed_at)),
                pid,
                id,
                cwd.escape_debug()
            )
            .unwrap();
        }
    }
    output
}

fn has_active_sessions(snapshot: &Snapshot) -> bool {
    snapshot.reports.iter().any(|report| {
        report.coverage == Coverage::Complete
            && report.sessions.iter().any(|row| {
                row.liveness == Liveness::Alive
                    && (matches!(row.activity, Activity::Working | Activity::Waiting)
                        || row.turn == Turn::Open)
            })
    })
}

/// The app renews keep-awake claims only from a completed process check. A
/// replacement snapshot carries the new check time while a claim could exist.
fn renews(app: bool, before: SystemTime, after: SystemTime, snapshot: &Snapshot) -> bool {
    app && after != before && has_active_sessions(snapshot)
}

/// Sequence numbers are scoped to a single child process. Each update replaces
/// the full snapshot, including removals and provider coverage changes.
pub fn watch(
    observer: ohmai_core::Observer,
    json: bool,
    mut out: impl std::io::Write,
) -> std::io::Result<()> {
    use std::time::{Duration, Instant};
    let mut stream = observer.watch();
    // Only the bundled app needs periodic proof of process identity. Reuse
    // discovery already done by watch. Standalone output stays change-driven.
    let app = json
        && stream.current().mode == Mode::Live
        && std::env::var_os("OHMAI_APP_OBSERVER").as_deref() == Some(std::ffi::OsStr::new("1"));
    let mut sequence = 0u64;
    let mut _collector = None;

    if stream.fallback() {
        eprintln!("ohmai: filesystem notifications unavailable, using periodic scans");
    }
    let mut event = "snapshot";
    loop {
        if json {
            let mut record = json!({
                "version": 1, "seq": sequence, "event": event,
                "at_ms": millis(stream.current().observed_at),
                "monitor": if stream.fallback() { "rescan" } else { "native" },
            });
            if let Some(connected) = stream.codex_server_connected() {
                record["codex_server"] = json!(if connected {
                    "connected"
                } else {
                    "unavailable"
                });
            }
            if matches!(event, "snapshot" | "update") {
                record["snapshot"] = machine(stream.current()).map_err(std::io::Error::other)?;
                if app {
                    record["snapshot"]["checked_at_ms"] = json!(millis(stream.last_full_scan()));
                }
            }
            serde_json::to_writer(&mut out, &record).map_err(std::io::Error::from)?;
            writeln!(out)?;
        } else {
            if let Some(connected) = stream.codex_server_connected() {
                writeln!(
                    out,
                    "Codex waits: {}",
                    if connected {
                        "connected"
                    } else {
                        "unavailable (files only)"
                    }
                )?;
            }
            writeln!(out, "{}", table(stream.current()))?;
        }
        out.flush()?;
        sequence += 1;
        if json && event == "snapshot" {
            event = "ready";
            continue;
        }
        // Flush the initial snapshot and readiness before starting any accounting.
        // The Mac app owns its importer.
        if stream.current().mode == Mode::Live
            && !app
            && matches!(event, "snapshot" | "ready")
            && std::env::var_os("OHMAI_WATCH_USAGE").as_deref() != Some(std::ffi::OsStr::new("0"))
        {
            _collector = ohmai_usage::Config::local().and_then(|c| ohmai_usage::collect(c).ok());
            if _collector.is_none() {
                eprintln!("ohmai: usage collection unavailable, session observation continues");
            }
        }
        let last = Instant::now();
        loop {
            let checked = stream.last_full_scan();
            let changed = stream.wait();
            if changed || renews(app, checked, stream.last_full_scan(), stream.current()) {
                event = "update";
                break;
            }
            if json && last.elapsed() >= Duration::from_secs(4) {
                event = "heartbeat";
                break;
            }
        }
    }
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
            background: false,
            liveness: Liveness::Unknown,
            activity_since: None,
            last_evidence_at: Some(UNIX_EPOCH),
        }
    }

    #[test]
    fn five_sessions_keep_distinct_ids_and_old_evidence() {
        let mut snapshot = Snapshot {
            mode: Mode::Live,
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
        assert_eq!(text.lines().count(), 8);
        assert_eq!(text.matches("/same/project").count(), 5);
        let row = text.lines().find(|line| line.contains("waiting")).unwrap();
        assert!(row.contains("identical-prefix-A"));
        assert!(text.contains("identical-prefix-B"));
        let data = render(&snapshot, true).unwrap();
        let value: serde_json::Value = serde_json::from_str(&data).unwrap();
        let open = &value["reports"][1]["sessions"][1];
        assert_eq!(open["turn"], "open");
        assert_eq!(open["freshness"], "stale");
        assert_eq!(open["last_evidence_at_ms"], 0);
        assert_eq!(value["observed_at_ms"], 7200000);
        snapshot.reports.reverse();
        snapshot.reports[0].sessions.reverse();
        assert_eq!(render(&snapshot, true).unwrap(), data);
        assert_eq!(render(&snapshot, false).unwrap(), text);
    }
    #[test]
    fn renews_only_after_a_new_check_with_a_live_active_session() {
        let before = UNIX_EPOCH + Duration::from_secs(60);
        let after = before + Duration::from_secs(60);
        let snapshot = |coverage, activity, turn, liveness| Snapshot {
            mode: Mode::Live,
            observed_at: after,
            reports: vec![Report {
                provider: Provider::Claude,
                coverage,
                sessions: vec![Session {
                    liveness,
                    ..session("a", activity, turn)
                }],
            }],
        };
        let active = snapshot(
            Coverage::Complete,
            Activity::Working,
            Turn::Unknown,
            Liveness::Alive,
        );
        assert!(renews(true, before, after, &active));
        // Standalone watch stays change-driven, and no new check means no renewal.
        assert!(!renews(false, before, after, &active));
        assert!(!renews(true, after, after, &active));
        for quiet in [
            snapshot(
                Coverage::Complete,
                Activity::Idle,
                Turn::Completed,
                Liveness::Alive,
            ),
            snapshot(
                Coverage::Complete,
                Activity::Working,
                Turn::Unknown,
                Liveness::Unknown,
            ),
            snapshot(
                Coverage::Partial,
                Activity::Waiting,
                Turn::Unknown,
                Liveness::Alive,
            ),
        ] {
            assert!(!renews(true, before, after, &quiet));
        }
        let open = snapshot(
            Coverage::Complete,
            Activity::Unknown,
            Turn::Open,
            Liveness::Alive,
        );
        assert!(renews(true, before, after, &open));
    }
}
