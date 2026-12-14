//! Coalesced filesystem notifications. Slow consumers can delay a rescan but cannot
//! accumulate an unbounded queue of changes or snapshots.
use crate::{Coverage, Observer, Provider, Snapshot, Sources, claude};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant, SystemTime},
};

const QUEUE: usize = 32;

/// Health check, full reconciliation and notification coalescing intervals.
/// Only tests shorten them.
#[derive(Clone, Copy)]
struct Timing {
    tick: Duration,
    reconcile: Duration,
    coalesce: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(5),
            reconcile: Duration::from_secs(60),
            coalesce: Duration::from_millis(200),
        }
    }
}

struct Notifications {
    _watcher: RecommendedWatcher,
    overflow: Arc<AtomicBool>,
    fallback: bool,
    roots: Vec<(PathBuf, bool)>,
}

fn subscribe(sources: &Sources, tx: SyncSender<Option<PathBuf>>) -> notify::Result<Notifications> {
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = overflow.clone();
    let mut watcher = RecommendedWatcher::new(
        move |event: notify::Result<Event>| {
            let Ok(event) = event else {
                lost.store(true, Ordering::Release);
                let _ = tx.try_send(Some(PathBuf::new()));
                return;
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            if event.need_rescan() || event.paths.is_empty() {
                lost.store(true, Ordering::Release);
                let _ = tx.try_send(Some(PathBuf::new()));
                return;
            }
            for path in event.paths {
                if tx.try_send(Some(path)).is_err() {
                    lost.store(true, Ordering::Release);
                    break;
                }
            }
        },
        Config::default().with_follow_symlinks(false),
    )?;
    let mut fallback = false;
    let mut roots = Vec::new();
    let mut register = |path: &Path, mode| {
        let present = path.is_dir() && !path.is_symlink();
        roots.push((path.to_owned(), present));
        if present && watcher.watch(path, mode).is_err() {
            fallback = true;
        }
    };
    match sources {
        Sources::Live { claude, codex, pi } => {
            register(claude, RecursiveMode::NonRecursive);
            register(codex, RecursiveMode::Recursive);
            register(pi, RecursiveMode::NonRecursive);
        }
        Sources::Replay { claude, codex, pi } => {
            let mut seen = std::collections::HashSet::new();
            for path in [claude, codex, pi].into_iter().flatten() {
                if seen.insert(path) {
                    register(path, RecursiveMode::NonRecursive);
                }
            }
        }
    }
    Ok(Notifications {
        _watcher: watcher,
        overflow,
        fallback,
        roots,
    })
}

pub struct Watch {
    observer: Observer,
    // None wakes for a status change. File notifications contain an absolute path.
    tx: SyncSender<Option<PathBuf>>,
    events: Receiver<Option<PathBuf>>,
    #[cfg(unix)]
    server: Option<crate::codex::server::Listener>,
    #[cfg(target_os = "macos")]
    exits: Option<crate::exits::Exits>,
    connected: Option<bool>,
    notifications: Option<Notifications>,
    tick: Instant,
    reconcile: Instant,
    current: Snapshot,
    last_full_scan: SystemTime,
    timing: Timing,
}

impl Observer {
    pub fn watch(self) -> Watch {
        self.watch_with(Timing::default())
    }

    fn watch_with(mut self, timing: Timing) -> Watch {
        // Register before discovery so a concurrent write cannot fall into a startup gap.
        let (tx, events) = mpsc::sync_channel(QUEUE);
        let notifications = subscribe(&self.sources, tx.clone()).ok();
        #[cfg(unix)]
        let server = self
            .server
            .take()
            .map(|path| crate::codex::server::Listener::new(path, tx.clone()));
        #[cfg(unix)]
        let connected = server.as_ref().map(|_| false);
        #[cfg(not(unix))]
        let connected = None;
        let current = self.snapshot(SystemTime::now());
        #[cfg(target_os = "macos")]
        let exits = if matches!(self.sources, Sources::Live { .. }) {
            crate::exits::Exits::new(tx.clone()).map(|mut listener| {
                listener.track(&current, false);
                listener
            })
        } else {
            None
        };
        Watch {
            #[cfg(target_os = "macos")]
            exits,
            observer: self,
            tx,
            events,
            #[cfg(unix)]
            server,
            connected,
            notifications,
            tick: Instant::now(),
            reconcile: Instant::now(),
            last_full_scan: current.observed_at,
            current,
            timing,
        }
    }
}

impl Watch {
    pub fn current(&self) -> &Snapshot {
        &self.current
    }

    /// Time of the last complete pass through discovery, including fresh process
    /// identity and writer checks. An unrelated notification never advances it.
    pub fn last_full_scan(&self) -> SystemTime {
        self.last_full_scan
    }

    pub fn codex_server_connected(&self) -> Option<bool> {
        self.connected
    }

    pub fn fallback(&self) -> bool {
        self.notifications.as_ref().is_none_or(|n| n.fallback)
    }

    /// Block until a change or a health check. True means replace the consumer's snapshot.
    pub fn wait(&mut self) -> bool {
        let timeout = self.timing.tick.saturating_sub(self.tick.elapsed());
        let mut changed = Vec::new();
        let mut reset = false;
        let mut overflow = false;
        if let Ok(event) = self.events.recv_timeout(timeout) {
            if event.is_some() {
                std::thread::sleep(self.timing.coalesce);
            }
            changed.extend(
                std::iter::once(event)
                    .chain(self.events.try_iter().take(QUEUE))
                    .flatten(),
            );
            if let Some(n) = &self.notifications {
                overflow = n.overflow.swap(false, Ordering::AcqRel);
            }
            changed.sort_unstable();
            changed.dedup();
            reset = changed.iter().any(|p| p.as_os_str().is_empty());
        }
        #[cfg(target_os = "macos")]
        let exited = self
            .exits
            .as_ref()
            .is_some_and(|listener| listener.take_pending());
        #[cfg(not(target_os = "macos"))]
        let exited = false;
        let scheduled = self.tick.elapsed() >= self.timing.tick;
        if scheduled {
            self.tick = Instant::now();
        }
        let tick = scheduled || exited;
        if tick {
            self.observer.codex.invalidate_writers();
            #[cfg(unix)]
            if let Some(server) = &mut self.server {
                server.retry();
            }
        }
        let now = SystemTime::now();
        let reconcile = self.reconcile.elapsed() >= self.timing.reconcile;
        let mut full = overflow || reconcile || (tick && self.fallback());
        if let Some(n) = &self.notifications {
            reset |= n
                .roots
                .iter()
                .any(|(root, present)| *present != (root.is_dir() && !root.is_symlink()));
        }
        reset |= reconcile && self.fallback();
        if reset {
            self.notifications = subscribe(&self.observer.sources, self.tx.clone()).ok();
            full = true;
        }
        let was = self.current.observed_at;
        let mut updated = self
            .current
            .reports
            .iter()
            .flat_map(|r| &r.sessions)
            .any(|s| s.freshness(was) != s.freshness(now));
        if full {
            self.reconcile = Instant::now();
            let mut next = self.observer.snapshot(now);
            #[cfg(unix)]
            if let Some(server) = &self.server {
                for report in &mut next.reports {
                    server.apply(report);
                }
            }
            updated |= next.reports != self.current.reports;
            self.current = next;
            self.last_full_scan = now;
        } else {
            if tick && matches!(self.observer.sources, Sources::Live { .. }) {
                self.observer.codex.check_cached(&mut changed);
            }
            for report in &mut self.current.reports {
                let mut next = match (&self.observer.sources, report.provider) {
                    (Sources::Live { claude: root, .. }, Provider::Claude)
                        if (tick
                            && (!report.sessions.is_empty()
                                || report.coverage == Coverage::Partial))
                            || changed.iter().any(|p| p.starts_with(root)) =>
                    {
                        claude::discover(root)
                    }
                    (Sources::Live { pi: root, .. }, Provider::Pi)
                        if (tick
                            && (!report.sessions.is_empty()
                                || report.coverage == Coverage::Partial))
                            || changed.iter().any(|p| p.starts_with(root)) =>
                    {
                        crate::pi::discover(root)
                    }
                    (Sources::Replay { pi: Some(root), .. }, Provider::Pi)
                        if !changed.is_empty()
                            || tick && report.coverage == Coverage::Unavailable =>
                    {
                        crate::pi::scan(root)
                    }
                    #[cfg(unix)]
                    (Sources::Live { codex: root, .. }, Provider::Codex)
                        if self
                            .server
                            .as_ref()
                            .is_some_and(|server| server.needs_discovery(report, tick)) =>
                    {
                        self.observer.codex.discover(root, now)
                    }
                    (Sources::Live { codex: root, .. }, Provider::Codex)
                        if changed.iter().any(|p| p.starts_with(root))
                            || cfg!(target_os = "macos")
                                && tick
                                && report.sessions.iter().any(|s| {
                                    matches!(s.turn, crate::Turn::Open | crate::Turn::Unknown)
                                }) =>
                    {
                        self.observer.codex.refresh(root, now, &changed)
                    }
                    (
                        Sources::Replay {
                            claude: Some(root), ..
                        },
                        Provider::Claude,
                    ) if !changed.is_empty()
                        || tick && report.coverage == Coverage::Unavailable =>
                    {
                        claude::scan(root)
                    }
                    (
                        Sources::Replay {
                            codex: Some(root), ..
                        },
                        Provider::Codex,
                    ) if !changed.is_empty()
                        || tick && report.coverage == Coverage::Unavailable =>
                    {
                        crate::codex::scan(root)
                    }
                    _ => {
                        #[cfg(unix)]
                        if let Some(server) = &self.server {
                            updated |= server.apply(report);
                        }
                        continue;
                    }
                };
                #[cfg(unix)]
                if let Some(server) = &self.server {
                    server.apply(&mut next);
                }
                updated |= *report != next;
                *report = next;
            }
            self.current.observed_at = now;
        }
        #[cfg(unix)]
        if let Some(server) = &self.server {
            let connected = Some(server.connected());
            updated |= self.connected != connected;
            self.connected = connected;
        }
        #[cfg(target_os = "macos")]
        if (updated || exited)
            && let Some(listener) = &mut self.exits
        {
            listener.track(&self.current, exited);
        }
        updated || reset
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Activity, Liveness};
    use std::{fs, time::UNIX_EPOCH};

    fn millis(time: SystemTime) -> u128 {
        time.duration_since(UNIX_EPOCH).unwrap().as_millis()
    }

    fn write_status(dir: &Path, status: &str, updated: SystemTime) {
        let pid = std::process::id();
        let now = millis(SystemTime::now());
        fs::write(
            dir.join(format!("{pid}.json")),
            format!(
                r#"{{"pid":{pid},"sessionId":"demo","status":"{status}","statusUpdatedAt":{},"startedAt":{now}}}"#,
                millis(updated)
            ),
        )
        .unwrap();
    }

    fn activity(watch: &Watch) -> Option<Activity> {
        let report = watch
            .current()
            .reports
            .iter()
            .find(|r| r.provider == Provider::Claude)?;
        let row = report.sessions.first()?;
        assert_eq!(row.liveness, Liveness::Alive);
        Some(row.activity)
    }

    /// The app renews keep-awake claims from `last_full_scan`. Health checks and
    /// change-driven refreshes must never advance it. Only reconciliation does.
    #[test]
    fn only_full_reconciliation_advances_the_process_check_time() {
        let home = tempfile::tempdir().unwrap();
        let claude = home.path().join("claude");
        fs::create_dir(&claude).unwrap();
        write_status(&claude, "busy", SystemTime::now());
        let timing = Timing {
            tick: Duration::from_millis(100),
            reconcile: Duration::from_millis(1500),
            coalesce: Duration::from_millis(10),
        };
        let started = Instant::now();
        let mut watch = Observer::new(Sources::Live {
            claude: claude.clone(),
            codex: home.path().join("codex"),
            pi: home.path().join("pi"),
        })
        .watch_with(timing);
        if watch.fallback() {
            // Without native notifications every tick is a full scan by design.
            return;
        }
        let first = watch.last_full_scan();
        assert_eq!(activity(&watch), Some(Activity::Working));

        // Status changes and health ticks well inside the reconciliation interval.
        // The session starts busy, so only waiting followed by busy proves a refresh ran.
        let mut saw_waiting = false;
        let mut saw_return = false;
        let mut waiting = false;
        while started.elapsed() < Duration::from_millis(900) {
            waiting = !waiting;
            write_status(
                &claude,
                if waiting { "waiting" } else { "busy" },
                SystemTime::now(),
            );
            let deadline = Instant::now() + Duration::from_millis(250);
            while Instant::now() < deadline && started.elapsed() < Duration::from_millis(900) {
                watch.wait();
                assert_eq!(
                    watch.last_full_scan(),
                    first,
                    "a partial pass advanced the check"
                );
            }
            match activity(&watch) {
                Some(Activity::Waiting) if waiting => saw_waiting = true,
                Some(Activity::Working) if !waiting && saw_waiting => saw_return = true,
                _ => {}
            }
        }
        assert!(saw_waiting && saw_return, "change-driven refresh never ran");

        while started.elapsed() < timing.reconcile + Duration::from_millis(500) {
            watch.wait();
        }
        assert!(
            watch.last_full_scan() > first,
            "reconciliation did not advance the check"
        );
    }
}
