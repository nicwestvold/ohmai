use ohmai_core::{Activity, Coverage, Liveness, Provider, Turn, claude};
use std::{
    fs,
    path::Path,
    time::{Duration, UNIX_EPOCH},
};
use tempfile::tempdir;

#[test]
fn a_running_command_is_working() {
    // Claude Code 2.1.346 added `shell` while a command it started is running.
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../Packages/OhmaiCore/Tests/OhmaiClaudeAdapterTests/Fixtures/claude-2.1.347/sessions",
    );
    let dir = tempdir().unwrap();
    fs::copy(fixtures.join("shell.json"), dir.path().join("4242.json")).unwrap();
    let report = claude::scan(dir.path());
    assert_eq!(report.coverage, Coverage::Complete);
    assert_eq!(report.sessions[0].activity, Activity::Working);
}

#[test]
fn a_session_run_by_the_background_daemon_is_marked() {
    // `claude --bg` (2.1.346+) records `"kind": "bg"`; interactive sessions say `interactive`.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Packages/OhmaiCore/Tests/OhmaiClaudeAdapterTests/Fixtures");
    let dir = tempdir().unwrap();
    for (fixture, background) in [
        ("claude-2.1.346/sessions/background.json", true),
        ("claude-2.1.347/sessions/shell.json", false),
        ("claude-2.1.325/sessions/busy.json", false),
    ] {
        fs::copy(root.join(fixture), dir.path().join("4242.json")).unwrap();
        let report = claude::scan(dir.path());
        assert_eq!(report.sessions[0].background, background, "{fixture}");
        assert_eq!(report.sessions[0].activity, Activity::Working, "{fixture}");
    }
}

#[test]
fn status_fixtures_are_independent_observations() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../Packages/OhmaiCore/Tests/OhmaiClaudeAdapterTests/Fixtures/claude-2.1.325/sessions",
    );
    let dir = tempdir().unwrap();
    for (name, activity) in [
        ("busy", Activity::Working),
        ("idle", Activity::Idle),
        ("waiting", Activity::Waiting),
    ] {
        fs::copy(
            fixtures.join(format!("{name}.json")),
            dir.path().join("4242.json"),
        )
        .unwrap();
        let report = claude::scan(dir.path());
        assert_eq!(report.provider, Provider::Claude);
        assert_eq!(report.coverage, Coverage::Complete);
        assert_eq!(report.sessions.len(), 1);
        let row = &report.sessions[0];
        assert_eq!(row.pid, Some(4242));
        assert_eq!(row.activity, activity);
        assert_eq!(row.liveness, Liveness::Unknown);
        assert_eq!(row.turn, Turn::Unknown);
        assert_eq!(
            row.activity_since,
            Some(UNIX_EPOCH + Duration::from_millis(1794702374093))
        );
    }
}

#[test]
fn preserves_unknown_status_and_skips_bad_files_without_leaking_contents() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("new.json"),
        r#"{"sessionId":"one","name":"SECRET","status":"SECRET"}"#,
    )
    .unwrap();
    fs::write(root.join("bad.json"), "{").unwrap();
    fs::write(root.join("missing.json"), "{}").unwrap();
    fs::write(root.join("huge.json"), " ".repeat(65537)).unwrap();
    let report = claude::scan(root);
    assert_eq!(report.coverage, Coverage::Partial);
    assert_eq!(report.sessions.len(), 1);
    let row = &report.sessions[0];
    assert_eq!(row.activity, Activity::Unknown);
    assert_eq!(row.last_evidence_at, None);
    assert_eq!(row.pid, None);
    assert!(!format!("{report:?}").contains("SECRET"));
}

#[test]
fn skips_subdirectories_other_extensions_and_links() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("skip.json")).unwrap();
    fs::write(root.join("skip.json/inner.json"), "{}").unwrap();
    fs::write(root.join("other.key"), "{}").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("other.key"), root.join("link.json")).unwrap();
    let report = claude::scan(root);
    assert_eq!(report.coverage, Coverage::Complete);
    assert!(report.sessions.is_empty());
    assert_eq!(
        claude::scan(&root.join("missing")).coverage,
        Coverage::Unavailable
    );
}
