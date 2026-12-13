use ohmai_core::{Activity, Coverage, Liveness, Provider, Turn, codex};
use std::{fs, path::Path};
use tempfile::tempdir;

#[test]
fn turn_outcome_does_not_imply_activity() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Packages/OhmaiCore/Tests/OhmaiCodexAdapterTests/Fixtures/codex-0.169.0");
    let dir = tempdir().unwrap();
    for (name, turn) in [
        ("open-turn", Turn::Open),
        ("complete", Turn::Completed),
        ("aborted", Turn::Interrupted),
    ] {
        fs::copy(
            fixtures.join(format!("{name}.jsonl")),
            dir.path().join("one.jsonl"),
        )
        .unwrap();
        let report = codex::scan(dir.path());
        assert_eq!(report.provider, Provider::Codex);
        assert_eq!(report.coverage, Coverage::Complete);
        assert_eq!(report.sessions.len(), 1);
        let row = &report.sessions[0];
        assert_eq!(row.turn, turn);
        assert_eq!(row.activity, Activity::Unknown);
        assert_eq!(row.liveness, Liveness::Unknown);
        assert!(row.last_evidence_at.is_some());
        assert_eq!(row.pid, None);
    }
}

const OPEN: &str = r#"{"type":"session_meta","payload":{"id":"demo","base_instructions":{"text":"SECRET"}}}
{"type":"event_msg","payload":{"type":"task_started"}}
"#;

#[test]
fn ignores_messages_and_preserves_outer_turn() {
    let dir = tempdir().unwrap();
    let extra = r#"{"type":"response_item","payload":{"type":"task_complete","text":"SECRET"}}
{"type":"event_msg","payload":{"type":"task_started"}}
{"type":"event_msg","payload":{"type":"turn_aborted"}}"#;
    fs::write(dir.path().join("one.jsonl"), format!("{OPEN}{extra}")).unwrap();
    let report = codex::scan(dir.path());
    assert_eq!(report.sessions[0].turn, Turn::Open);
    assert_eq!(report.sessions[0].last_evidence_at, None);
    assert!(!format!("{report:?}").contains("SECRET"));
}

#[test]
fn malformed_or_oversized_records_exclude_the_file() {
    let dir = tempdir().unwrap();
    for suffix in [
        r#"{"type":!}"#.to_owned(),
        "{\n".to_owned(),
        format!(
            r#"{{"type":"response_item","payload":"{}"}}"#,
            "x".repeat(4 * 1024 * 1024)
        ),
    ] {
        fs::write(dir.path().join("bad.jsonl"), format!("{OPEN}{suffix}")).unwrap();
        let report = codex::scan(dir.path());
        assert_eq!(report.coverage, Coverage::Partial);
        assert!(report.sessions.is_empty());
    }
}

#[test]
fn partial_tail_keeps_only_complete_evidence() {
    let dir = tempdir().unwrap();
    let suffix = r#"{"type":"event_msg","payload":{"type":"task_complete","text":"SECRET"#;
    fs::write(dir.path().join("one.jsonl"), format!("{OPEN}{suffix}")).unwrap();
    let report = codex::scan(dir.path());
    assert_eq!(report.coverage, Coverage::Partial);
    assert_eq!(report.sessions[0].turn, Turn::Open);
    assert!(!format!("{report:?}").contains("SECRET"));
}

#[test]
fn duplicate_starts_and_late_ends_do_not_corrupt_nested_turns() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("one.jsonl");
    let mut data = String::from("{\"type\":\"session_meta\",\"payload\":{\"id\":\"demo\"}}\n");
    for (payload, expected) in [
        (
            r#"{"type":"task_started","turn_attribution":{"turn_id":"a"}}"#,
            Turn::Open,
        ),
        (r#"{"type":"task_started","turn_id":"a"}"#, Turn::Open),
        (
            r#"{"type":"task_started","turn_id":"b","root_turn_id":"a"}"#,
            Turn::Open,
        ),
        (r#"{"type":"turn_aborted","turn_id":"b"}"#, Turn::Open),
        (
            r#"{"type":"task_complete","turn_id":"b","root_turn_id":"a"}"#,
            Turn::Open,
        ),
        (
            r#"{"type":"task_complete","root_turn_id":"a"}"#,
            Turn::Completed,
        ),
        (r#"{"type":"task_started","turn_id":"c"}"#, Turn::Open),
        (r#"{"type":"task_complete","turn_id":"a"}"#, Turn::Open),
        (
            r#"{"type":"turn_aborted","turn_id":"c"}"#,
            Turn::Interrupted,
        ),
        (
            r#"{"type":"task_complete","turn_id":"c"}"#,
            Turn::Interrupted,
        ),
    ] {
        data.push_str(&format!(
            "{{\"type\":\"event_msg\",\"payload\":{payload}}}\n"
        ));
        fs::write(&path, &data).unwrap();
        assert_eq!(
            codex::scan(dir.path()).sessions[0].turn,
            expected,
            "{payload}"
        );
    }
}
