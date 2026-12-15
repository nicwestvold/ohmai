use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::tempdir;

const DB: &str = ".local/share/ohmai/usage.sqlite";
const SINCE: &[&str] = &["--since", "2020-01-01"];

fn cli(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ohmai"));
    cmd.env_clear().env("HOME", home).env("TZ", "UTC");
    cmd
}

fn report(home: &Path, args: &[&str], partial: bool) -> Value {
    let result = cli(home)
        .args(["usage", "--json"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(i32::from(partial)),
        "{:?}",
        result
    );
    assert_eq!(result.stderr.is_empty(), !partial);
    let data: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(data["partial"], partial);
    assert_eq!(data["version"], 1);
    data
}

fn file(home: &Path, name: &str) -> PathBuf {
    let p = home.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    p
}

#[test]
fn sanitized_transcripts_match_provider_counts_and_survive_rotation_and_deletion() {
    let tmp = tempdir().unwrap();
    let home = tmp.path();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Packages/OhmaiCore/Tests/OhmaiTranscriptsTests/Fixtures");
    let mut paths = Vec::new();
    for (source, dest) in [
        (
            "claude-2.1.325/session.jsonl",
            ".claude/projects/demo/session.jsonl",
        ),
        (
            "codex-0.169.0/rollout.jsonl",
            ".codex/sessions/2026/11/rollout-test.jsonl",
        ),
        (
            "pi-1.5.2/session.jsonl",
            ".pi/agent/sessions/2026_00000000-0000-7000-8000-000000000002.jsonl",
        ),
    ] {
        let p = file(home, dest);
        let data = fs::read_to_string(fixtures.join(source)).unwrap();
        fs::write(&p, data.replace("2026-11-", "2021-11-")).unwrap();
        paths.push(p);
    }
    let first = report(home, SINCE, false);
    let g = &first["groups"];
    assert_eq!(g["claude"]["responses"], 3);
    assert_eq!(g["claude"]["cache_write_1h"], 24722);
    assert_eq!(g["claude"]["tokens"], 151659);
    assert_eq!(g["codex"]["responses"], 6);
    assert_eq!(g["codex"]["input"], 5293);
    assert_eq!(g["codex"]["cache_read"], 94848);
    assert_eq!(g["codex"]["reasoning"], 67);
    // gpt-6.1-sol: 5,293 input × $2 + 94,848 cached × $0.10 + 1,131 output × $10, per million.
    assert_eq!(g["codex"]["unpriced_tokens"], 0);
    assert!((g["codex"]["cost_usd"].as_f64().unwrap() - 0.0313808).abs() < 1e-12);
    assert_eq!(g["pi"]["tokens"], 43002);
    assert_eq!(g["pi"]["cost_usd"], 0.022548);
    let total = &first["total"];
    assert_eq!(total["responses"], 12);
    assert_eq!(total["tokens"], 295933);
    // Every fixture model is priced, so the total is exact, not a lower bound.
    assert_eq!(total["unpriced_tokens"], 0);
    assert!(total["known_cost_usd"].as_f64().unwrap() > 0.0);
    assert_eq!(total["cost_usd"], total["known_cost_usd"]);
    let copy = paths[0].with_file_name("copy.jsonl");
    fs::copy(&paths[0], &copy).unwrap();
    assert_eq!(&report(home, SINCE, false)["total"], total);
    for path in paths.into_iter().chain([copy]) {
        fs::remove_file(path).unwrap();
    }
    assert_eq!(&report(home, SINCE, false)["total"], total);
    let by_model = report(
        home,
        &["--since", "2020-01-01", "--by", "model", "--agent", "pi"],
        false,
    );
    assert_eq!(
        by_model["groups"]["openai-codex/gpt-6.1-sol"]["cost_usd"],
        0.0
    );
    assert_eq!(by_model["total"]["responses"], 3);
    let text = cli(home).arg("usage").args(SINCE).output().unwrap();
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(!text.contains("lower bound"));
}

#[test]
fn split_records_resume_with_context_and_truncation_keeps_old_history() {
    let tmp = tempdir().unwrap();
    let home = tmp.path();
    let path = file(home, ".codex/sessions/rollout-demo.jsonl");
    let header = r#"{"type":"session_meta","payload":{"id":"abc","cwd":"/example","instructions":"secret-message-marker"}}
{"type":"turn_context","payload":{"model":"example-model"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":999}}}}
"#;
    let line = r#"{"type":"token_usage_record","timestamp":"2025-01-01T00:00:00Z","payload":{"response_id":"r1","usage":{"input_tokens":10,"cached_input_tokens":3,"output_tokens":2}}}
"#;
    fs::write(&path, format!("{header}{}", &line[..30])).unwrap();
    assert_eq!(report(home, SINCE, true)["total"]["tokens"], 0);
    let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
    f.write_all(&line.as_bytes()[30..]).unwrap();
    drop(f);
    let args = [
        "--since",
        "2025-01-01",
        "--session",
        "abc",
        "--project",
        "/example",
        "--by",
        "model",
    ];
    let result = report(home, &args, false);
    assert_eq!(result["groups"]["example-model"]["tokens"], 12);
    assert_eq!(
        report(home, &["--since", "2025-01-02"], false)["total"]["tokens"],
        0
    );
    fs::write(&path, line.replace("r1", "r2")).unwrap();
    assert_eq!(report(home, SINCE, false)["total"]["tokens"], 24);
    assert_eq!(report(home, &args, false)["total"]["tokens"], 12);
    fs::write(&path, line.replace("r1", "r3")).unwrap();
    assert_eq!(report(home, SINCE, false)["total"]["tokens"], 36);
    assert!(!result.to_string().contains("secret-message-marker"));
    for file in fs::read_dir(home.join(DB).parent().unwrap()).unwrap() {
        let data = fs::read(file.unwrap().path()).unwrap();
        assert!(!String::from_utf8_lossy(&data).contains("secret-message-marker"));
    }
}

#[test]
fn oversized_and_bad_records_are_partial_and_do_not_hide_good_records() {
    let tmp = tempdir().unwrap();
    let home = tmp.path();
    let path = file(home, ".claude/projects/bad.jsonl");
    fs::write(&path, vec![b'x'; 5 * 1024 * 1024]).unwrap();
    assert_eq!(report(home, SINCE, true)["total"]["responses"], 0);
    let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(f).unwrap();
    writeln!(f, r#"{{"usage":invalid}}"#).unwrap();
    for n in [-5, 20] {
        writeln!(
            f,
            "{}",
            serde_json::json!({"type":"assistant","timestamp":1609459200000i64,
            "message":{"id":n.to_string(),"model":"unknown","usage":{"input_tokens":n}}})
        )
        .unwrap();
    }
    // No published price: $0, so it adds no unpriced tokens, but it is counted apart.
    writeln!(
        f,
        "{}",
        serde_json::json!({"type":"assistant","timestamp":1609459200000i64,
        "message":{"id":"review","model":"codex-auto-review","usage":{"input_tokens":30}}})
    )
    .unwrap();
    drop(f);
    for _ in 0..2 {
        let result = report(home, SINCE, true);
        assert_eq!(result["total"]["responses"], 2);
        assert_eq!(result["total"]["unpriced_tokens"], 20);
        assert_eq!(result["total"]["no_published_price_tokens"], 30);
        assert_eq!(result["total"]["known_cost_usd"], 0.0);
        assert!(result["total"]["cost_usd"].is_null());
    }
    let text = cli(home).arg("usage").args(SINCE).output().unwrap();
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("unpriced") && text.contains("lower bound"));
    assert!(text.contains("30 tokens are from models with no published price, counted as $0."));
}

#[test]
fn listing_and_bad_arguments_do_not_open_the_ledger() {
    let tmp = tempdir().unwrap();
    let home = tmp.path();
    for flags in [
        ["--since", "2026-02-29"],
        ["--today", "--month"],
        ["--agent", "other"],
        ["--by", "cost"],
    ] {
        let out = cli(home).arg("usage").args(flags).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
    assert!(cli(home).arg("ls").output().unwrap().status.success());
    assert!(!home.join(DB).exists());
    let empty = report(home, &[], false);
    assert_eq!(empty["total"]["tokens"], 0);
    assert!(empty["since"].as_str().unwrap().ends_with("-01"));
}

#[test]
fn simultaneous_first_imports_share_one_ledger() {
    use std::process::Stdio;
    let tmp = tempdir().unwrap();
    let home = tmp.path();
    let path = file(home, ".claude/projects/test.jsonl");
    fs::write(path, r#"{"type":"assistant","message":{"id":"a","model":"test","usage":{"input_tokens":1}},"timestamp":1609459200000}
"#).unwrap();
    let children: Vec<_> = (0..6)
        .map(|_| {
            cli(home)
                .args(["usage", "--json"])
                .args(SINCE)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for child in children {
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let data: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(data["total"]["responses"], 1);
    }
    assert_eq!(report(home, SINCE, false)["total"]["tokens"], 1);
}

#[test]
fn app_owned_watch_never_creates_a_second_ledger() {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
    };
    let tmp = tempdir().unwrap();
    let home = tmp.path();
    let mut child = cli(home)
        .args(["watch", "--json"])
        .env("OHMAI_APP_OBSERVER", "1")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let reader = BufReader::new(child.stdout.take().unwrap());
    let events: Vec<_> = reader.lines().take(3).collect();
    let _ = child.kill();
    child.wait().unwrap();
    let kinds: Vec<_> = events
        .into_iter()
        .map(|line| {
            let data: Value = serde_json::from_str(&line.unwrap()).unwrap();
            if data["event"] == "snapshot" {
                assert_eq!(data["snapshot"]["checked_at_ms"], data["at_ms"]);
            } else {
                assert!(data.get("snapshot").is_none());
            }
            data["event"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(kinds, ["snapshot", "ready", "heartbeat"]);
    assert!(!home.join(DB).exists());
}
