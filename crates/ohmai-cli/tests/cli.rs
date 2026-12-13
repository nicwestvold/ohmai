use std::process::Command;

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
