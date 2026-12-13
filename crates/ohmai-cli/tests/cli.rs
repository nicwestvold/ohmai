use serde_json::Value;
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

#[test]
fn help_and_version_write_only_to_stdout() {
    for (flag, expected) in [
        ("--help", "Usage: ohmai"),
        ("--version", env!("CARGO_PKG_VERSION")),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_ohmai"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8(output.stdout).unwrap().contains(expected));
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn invalid_arguments_leave_stdout_empty() {
    for args in [vec!["--unknown"], vec!["--version", "extra"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_ohmai"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}

fn listing() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ohmai"));
    cmd.arg("ls");
    cmd
}

#[test]
fn rejects_missing_values_and_duplicate_flags() {
    for args in [
        vec!["--claude-dir", "--json"],
        vec!["--codex-dir", "one", "--codex-dir", "two"],
    ] {
        let out = listing().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn mixed_fixtures_distinguish_waiting_from_an_open_turn() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Packages/OhmaiCore/Tests");
    let dir = tempdir().unwrap();
    fs::copy(
        fixtures.join("OhmaiClaudeAdapterTests/Fixtures/claude-2.1.325/sessions/waiting.json"),
        dir.path().join("waiting.json"),
    )
    .unwrap();
    fs::copy(
        fixtures.join("OhmaiCodexAdapterTests/Fixtures/codex-0.169.0/open-turn.jsonl"),
        dir.path().join("open.jsonl"),
    )
    .unwrap();
    let out = listing()
        .arg("--codex-dir")
        .arg(dir.path())
        .arg("--claude-dir")
        .arg(dir.path())
        .arg("--json")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["version"], 1);
    assert!(v["observed_at_ms"].is_number());
    let reports = v["reports"].as_array().unwrap();
    assert_eq!(reports.len(), 2);
    let claude = &reports[0]["sessions"][0];
    assert_eq!(claude["activity"], "waiting");
    assert_eq!(claude["activity_since_ms"], 1794702374093u64);
    let codex = &reports[1]["sessions"][0];
    assert_eq!(codex["turn"], "open");
    assert_eq!(codex["activity"], "unknown");
    assert_eq!(codex["pid"], Value::Null);
    for report in reports {
        assert_eq!(report["coverage"], "complete");
        assert_eq!(report["sessions"][0]["liveness"], "unknown");
    }
}

#[test]
fn distinguishes_empty_missing_and_malformed_inputs() {
    let dir = tempdir().unwrap();
    let mut cmd = listing();
    cmd.arg("--claude-dir").arg(dir.path()).arg("--json");
    let empty = cmd.output().unwrap();
    assert!(empty.status.success());
    let v: Value = serde_json::from_slice(&empty.stdout).unwrap();
    assert_eq!(v["reports"][0]["sessions"], serde_json::json!([]));
    fs::write(dir.path().join("bad.json"), "SECRET").unwrap();
    fs::write(
        dir.path().join("good.json"),
        r#"{"sessionId":"retained","name":"SECRET"}"#,
    )
    .unwrap();
    let out = cmd
        .arg("--codex-dir")
        .arg(dir.path().join("missing"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(!out.stderr.is_empty());
    for stream in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains("SECRET"));
    }
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["reports"][0]["coverage"], "partial");
    assert_eq!(v["reports"][0]["sessions"][0]["id"], "retained");
    assert_eq!(v["reports"][1]["coverage"], "unavailable");
}

#[test]
fn default_sources_are_live_and_explicit_paths_are_isolated() {
    let dir = tempdir().unwrap();
    let nested = dir.path().join("sessions/2026/12/12");
    fs::create_dir_all(&nested).unwrap();
    fs::write(
        nested.join("rollout-example.jsonl"),
        r#"{"type":"session_meta","payload":{"id":"demo"}}
{"timestamp":"2001-01-01T00:00:00Z","type":"event_msg","payload":{"type":"task_started"}}"#,
    )
    .unwrap();
    let mut cmd = listing();
    cmd.env("CLAUDE_CONFIG_DIR", dir.path().join("absent"))
        .env("CODEX_HOME", dir.path())
        .arg("--json");
    let live = cmd.output().unwrap();
    assert!(live.status.success());
    let v: Value = serde_json::from_slice(&live.stdout).unwrap();
    assert_eq!(v["mode"], "live");
    assert_eq!(v["reports"][0]["coverage"], "absent");
    assert_eq!(v["reports"][1]["sessions"][0]["freshness"], "stale");
    assert_eq!(v["reports"][1]["sessions"][0]["turn"], "open");
    let replay = cmd.arg("--claude-dir").arg(dir.path()).output().unwrap();
    let v: Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(v["mode"], "replay");
    assert_eq!(v["reports"].as_array().unwrap().len(), 1);
}
