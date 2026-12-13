//! Inspect only candidate PIDs. No process command lines.
use std::{collections::HashMap, time::SystemTime};

pub(crate) type Starts = HashMap<u32, SystemTime>;

/// Claude's procStart and ps lstart use the same English, UTC ctime layout.
pub(crate) fn start_time(text: &str) -> Option<SystemTime> {
    let mut parts = text.split_ascii_whitespace();
    parts.next()?;
    let month = parts.next()?;
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = months.iter().position(|m| *m == month)? + 1;
    let day = parts.next()?.parse::<u8>().ok()?;
    let clock = parts.next()?;
    let year = parts.next()?;
    humantime::parse_rfc3339(&format!("{year}-{month:02}-{day:02}T{clock}Z")).ok()
}

/// Avoid spawning a ps child every time a Claude status file changes.
#[cfg(target_os = "macos")]
pub(crate) fn starts(pids: &[u32]) -> Option<Starts> {
    use std::{mem::MaybeUninit, time::Duration};
    let mut starts = Starts::new();
    for &pid in pids {
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: PROC_PIDTBSDINFO writes a proc_bsdinfo into the provided
        // aligned buffer. Only inspect it when the kernel returned the full size.
        let count = unsafe {
            libc::proc_pidinfo(
                pid.try_into().ok()?,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if count != size {
            if count <= 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                continue;
            }
            return None;
        }
        // SAFETY: the full structure was initialized above.
        let info = unsafe { info.assume_init() };
        if info.pbi_status != libc::SZOMB {
            starts.insert(
                pid,
                SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(info.pbi_start_tvsec))?,
            );
        }
    }
    Some(starts)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn starts(pids: &[u32]) -> Option<Starts> {
    use std::process::Command;
    // Including ourselves distinguishes "all candidates exited" from ps failure.
    let own = std::process::id();
    let mut ids = own.to_string();
    for pid in pids {
        ids.push(',');
        ids.push_str(&pid.to_string());
    }
    let output = Command::new("/bin/ps")
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .args(["-p", &ids, "-o", "pid=,stat=,lstart="])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let starts = parse(std::str::from_utf8(&output.stdout).ok()?)?;
    starts.contains_key(&own).then_some(starts)
}

#[cfg(any(test, not(target_os = "macos")))]
fn parse(text: &str) -> Option<Starts> {
    let mut starts = Starts::new();
    for line in text.lines() {
        let (pid, tail) = line.trim().split_once(char::is_whitespace)?;
        let (state, time) = tail.trim_start().split_once(char::is_whitespace)?;
        if !state.starts_with('Z') {
            starts.insert(pid.parse().ok()?, start_time(time)?);
        }
    }
    Some(starts)
}

#[test]
fn parses_padded_utc_times_and_ignores_zombies() {
    let starts =
        parse("  42 S+   Sat Nov  7 00:02:03 2026  \n  43 Z   Sat Nov  7 00:02:03 2026").unwrap();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[&42],
        humantime::parse_rfc3339("2026-11-07T00:02:03Z").unwrap()
    );
    assert!(parse("unexpected").is_none());
}
