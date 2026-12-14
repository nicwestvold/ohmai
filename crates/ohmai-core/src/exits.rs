//! One blocking macOS queue for live agent exits. Notifications only wake the
//! observer. The normal discovery pass still validates process start times.
use crate::Snapshot;
use std::{
    collections::HashSet,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
    thread,
};

pub(crate) struct Exits {
    queue: Arc<OwnedFd>,
    pending: Arc<AtomicBool>,
    watched: HashSet<u32>,
}

fn event(ident: u32, filter: i16, flags: u16, fflags: u32) -> libc::kevent {
    libc::kevent {
        ident: ident as usize,
        filter,
        flags,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    }
}

fn change(queue: &OwnedFd, registration: libc::kevent) -> bool {
    // SAFETY: one initialized change, no returned event buffer. No pointer is retained.
    unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            &registration,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        ) == 0
    }
}

impl Exits {
    pub fn new(wake: SyncSender<Option<PathBuf>>) -> Option<Self> {
        // SAFETY: kqueue takes no arguments. Transfer ownership of a successful result once.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return None;
        }
        // SAFETY: fd is a fresh, valid descriptor owned by this function.
        let queue = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        if !change(&queue, event(0, libc::EVFILT_USER, libc::EV_ADD, 0)) {
            return None;
        }
        let pending = Arc::new(AtomicBool::new(false));
        let reader = queue.clone();
        let flag = pending.clone();
        thread::Builder::new()
            .name("ohmai-exits".into())
            .spawn(move || {
                let mut next = event(0, 0, 0, 0);
                loop {
                    // SAFETY: the reader owns the queue and provides one writable event.
                    let count = unsafe {
                        libc::kevent(
                            reader.as_raw_fd(),
                            std::ptr::null(),
                            0,
                            &mut next,
                            1,
                            std::ptr::null(),
                        )
                    };
                    if count < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
                    {
                        continue;
                    }
                    if count != 1 || next.filter == libc::EVFILT_USER {
                        return;
                    }
                    if !flag.swap(true, Ordering::AcqRel) {
                        // A full channel already guarantees a wake.
                        let _ = wake.try_send(None);
                    }
                }
            })
            .ok()?;
        Some(Self {
            queue,
            pending,
            watched: HashSet::new(),
        })
    }

    pub fn take_pending(&self) -> bool {
        self.pending.swap(false, Ordering::AcqRel)
    }

    pub fn track(&mut self, snapshot: &Snapshot, rearm: bool) {
        let current: HashSet<_> = snapshot
            .reports
            .iter()
            .flat_map(|r| &r.sessions)
            .filter_map(|s| s.pid)
            .collect();
        for pid in self.watched.difference(&current) {
            change(
                &self.queue,
                event(*pid, libc::EVFILT_PROC, libc::EV_DELETE, 0),
            );
        }
        for &pid in &current {
            if rearm || !self.watched.contains(&pid) {
                // If a process is inaccessible, the five-second check still runs.
                change(
                    &self.queue,
                    event(
                        pid,
                        libc::EVFILT_PROC,
                        libc::EV_ADD | libc::EV_ONESHOT,
                        libc::NOTE_EXIT,
                    ),
                );
            }
        }
        self.watched = current;
    }
}

impl Drop for Exits {
    fn drop(&mut self) {
        // Wake the blocking reader so its descriptor is released on shutdown.
        change(
            &self.queue,
            event(0, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Observer, Sources};
    use std::{
        fs,
        process::Command,
        sync::mpsc,
        time::{Duration, SystemTime},
    };

    #[test]
    fn exit_wakes_without_a_file_change_and_drop_releases_the_reader() {
        let tmp = tempfile::tempdir().unwrap();
        let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        let status = format!(r#"{{"pid":{pid},"sessionId":"test","status":"waiting"}}"#);
        fs::write(tmp.path().join(format!("{pid}.json")), status).unwrap();
        let snapshot = Observer::new(Sources::Live {
            claude: tmp.path().into(),
            codex: tmp.path().join("absent"),
            pi: tmp.path().join("pi"),
        })
        .snapshot(SystemTime::now());
        let (tx, rx) = mpsc::sync_channel(1);
        let mut exits = Exits::new(tx).unwrap();
        exits.track(&snapshot, false);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), None);
        assert!(exits.take_pending());
        assert!(!exits.take_pending());
        let queue = Arc::downgrade(&exits.queue);
        drop(exits);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(queue.upgrade().is_none());
    }

    #[test]
    fn idle_reader_stops_without_waiting_for_a_process_exit() {
        let (tx, rx) = mpsc::sync_channel(1);
        let exits = Exits::new(tx).unwrap();
        drop(exits);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
