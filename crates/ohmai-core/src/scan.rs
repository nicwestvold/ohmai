use crate::{Coverage, Provider, Report, Session};
use std::{fs, path::Path};

/// Inspect one explicit directory. Keep file contents and parser errors inside the reader.
pub(crate) fn directory(
    root: &Path,
    provider: Provider,
    extension: &str,
    read: fn(fs::File) -> Option<Session>,
) -> Report {
    let mut report = Report {
        provider,
        coverage: Coverage::Unavailable,
        sessions: Vec::new(),
    };
    if root.is_symlink() {
        return report;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return report;
    };
    report.coverage = Coverage::Complete;
    for entry in entries {
        let Ok(entry) = entry else {
            report.coverage = Coverage::Partial;
            continue;
        };
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != extension) {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if !kind.is_file() => continue,
            Err(_) => {
                report.coverage = Coverage::Partial;
                continue;
            }
            _ => {}
        }
        match fs::File::open(path).ok().and_then(read) {
            Some(session) => report.sessions.push(session),
            None => report.coverage = Coverage::Partial,
        }
    }
    report
}
