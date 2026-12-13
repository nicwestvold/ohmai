use crate::{Coverage, Provider, Report, Session};
use std::{fs, path::Path};

/// Inspect one explicit directory. Keep file contents and parser errors inside the reader.
pub(crate) fn directory(
    root: &Path,
    provider: Provider,
    extension: &str,
    read: fn(fs::File, &mut Coverage) -> Option<Session>,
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
    for (index, entry) in entries.enumerate() {
        if index >= 16384 || report.sessions.len() >= 512 {
            report.coverage = Coverage::Partial;
            break;
        }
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
        match fs::File::open(path)
            .ok()
            .and_then(|file| read(file, &mut report.coverage))
        {
            Some(session) => report.sessions.push(session),
            None => report.coverage = Coverage::Partial,
        }
    }
    report
}

/// Limit metadata work even in a large archive. Visit newer date directories first.
pub(crate) fn candidates(
    root: &Path,
    report: &mut Report,
    depth: usize,
    matches: fn(&Path) -> bool,
) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    visit(root, report, depth, matches, |path, _| files.push(path));
    files
}

pub(crate) fn visit(
    root: &Path,
    report: &mut Report,
    depth: usize,
    matches: fn(&Path) -> bool,
    mut accept: impl FnMut(std::path::PathBuf, &mut Report),
) {
    let mut remaining = 16_384;
    let mut dirs = vec![(root.to_owned(), depth)];
    while let Some((dir, levels)) = dirs.pop() {
        if dir.is_symlink() {
            report.coverage = if dir == root {
                Coverage::Unavailable
            } else {
                Coverage::Partial
            };
            continue;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                report.coverage = if dir != root {
                    Coverage::Partial
                } else if e.kind() == std::io::ErrorKind::NotFound {
                    Coverage::Absent
                } else {
                    Coverage::Unavailable
                };
                continue;
            }
        };
        let first = dirs.len();
        for entry in entries {
            if remaining == 0 {
                report.coverage = Coverage::Partial;
                return;
            }
            remaining -= 1;
            let Ok((path, kind)) = entry.and_then(|e| Ok((e.path(), e.file_type()?))) else {
                report.coverage = Coverage::Partial;
                continue;
            };
            if kind.is_dir() && depth > 0 {
                if levels == 0 {
                    report.coverage = Coverage::Partial;
                } else {
                    dirs.push((path, levels - 1));
                }
            } else if kind.is_file() && matches(&path) {
                accept(path, report);
            }
        }
        dirs[first..].sort_unstable();
    }
}

/// Bound the retained metadata even for malformed multi-megabyte input fields.
pub(crate) fn valid_metadata(id: &str, cwd: Option<&Path>) -> bool {
    !id.trim().is_empty() && id.len() <= 256 && cwd.is_none_or(|p| p.as_os_str().len() <= 4096)
}
