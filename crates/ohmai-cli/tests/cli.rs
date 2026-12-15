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
    cmd.env("HOME", dir.path())
        .env("CLAUDE_CONFIG_DIR", dir.path().join("absent"))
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

#[test]
fn watch_streams_initial_state_readiness_and_replacements() {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
        sync::mpsc,
        time::Duration,
    };

    let dir = tempdir().unwrap();
    let path = dir.path().join("one.json");
    let mut child = Command::new(env!("CARGO_BIN_EXE_ohmai"))
        .env_clear()
        .env("HOME", dir.path())
        .args(["watch", "--json", "--claude-dir"])
        .arg(dir.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut seq = 0;
        let mut next = || {
            let line = rx.recv_timeout(Duration::from_secs(12)).unwrap();
            let event: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(event["version"], 1);
            assert_eq!(event["seq"], seq);
            seq += 1;
            event
        };
        let initial = next();
        assert_eq!(initial["event"], "snapshot");
        assert_eq!(initial["snapshot"]["mode"], "replay");
        assert_eq!(
            initial["snapshot"]["reports"][0]["sessions"],
            serde_json::json!([])
        );
        assert_eq!(next()["event"], "ready");
        let mut update = || {
            for _ in 0..3 {
                let record = next();
                if record["event"] == "update" {
                    return record["snapshot"]["reports"][0].clone();
                }
                assert_eq!(record["event"], "heartbeat");
            }
            panic!("watch missed a state change");
        };
        fs::write(&path, r#"{"sessionId":"example","status":"waiting"}"#).unwrap();
        assert_eq!(update()["sessions"][0]["activity"], "waiting");
        fs::remove_file(&path).unwrap();
        assert_eq!(update()["sessions"], serde_json::json!([]));
    }));
    let _ = child.kill();
    child.wait().unwrap();
    reader.join().unwrap();
    assert!(!dir.path().join(".local/share/ohmai").exists());
    if let Err(reason) = result {
        std::panic::resume_unwind(reason);
    }
}

#[test]
fn pi_replay_is_isolated_and_live_reports_have_stable_order() {
    let dir = tempdir().unwrap();
    let pi = dir.path().join("Library/Application Support/ohmai/pi");
    fs::create_dir_all(&pi).unwrap();
    let mut cmd = listing();
    cmd.env("HOME", dir.path())
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .arg("--json");
    let live = cmd.output().unwrap();
    assert!(live.status.success());
    let json: Value = serde_json::from_slice(&live.stdout).unwrap();
    assert_eq!(
        json["reports"],
        serde_json::json!([
            {"provider":"claude","coverage":"absent","sessions":[]},
            {"provider":"codex","coverage":"absent","sessions":[]},
            {"provider":"pi","coverage":"complete","sessions":[]}
        ])
    );
    fs::write(
        pi.join("123.json"),
        r#"{"v":1,"pid":123,"status":"waiting","sessionFile":"SECRET"}"#,
    )
    .unwrap();
    let out = cmd.arg("--pi-dir").arg(&pi).output().unwrap();
    assert!(out.status.success());
    let replay: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        replay["reports"],
        serde_json::json!([
            {"provider":"pi","coverage":"complete","sessions":[{
                "id":"pid-123","pid":123,"activity":"waiting","activity_since_ms":null,
                "last_evidence_at_ms":null,"turn":"unknown","liveness":"unknown",
                "freshness":"unknown","cwd":null,"background":false
            }]}
        ])
    );
}

#[test]
fn server_observation_is_opt_in_and_live_watch_only() {
    for args in [
        vec!["ls", "--codex-server"],
        vec!["watch", "--codex-server", "--pi-dir", "example"],
        vec!["watch", "--codex-server", "--codex-server"],
        vec!["watch", "--no-daemon"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_ohmai"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
    }
}
