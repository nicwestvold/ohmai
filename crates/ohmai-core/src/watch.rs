//! Coalesced filesystem notifications. Slow consumers can delay a rescan but cannot
//! accumulate an unbounded queue of changes or snapshots.
use crate::{Coverage, Observer, Provider, Snapshot, Sources, claude};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant, SystemTime},
};

const TICK: Duration = Duration::from_secs(5);
const RECONCILE: Duration = Duration::from_secs(60);
const COALESCE: Duration = Duration::from_millis(200);
const QUEUE: usize = 32;

struct Notifications {
    _watcher: RecommendedWatcher,
    paths: Receiver<PathBuf>,
    overflow: Arc<AtomicBool>,
    fallback: bool,
    roots: Vec<(PathBuf, bool)>,
}

fn subscribe(sources: &Sources) -> notify::Result<Notifications> {
    let (tx, paths) = mpsc::sync_channel(QUEUE);
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = overflow.clone();
    let mut watcher = RecommendedWatcher::new(
        move |event: notify::Result<Event>| {
            let Ok(event) = event else {
                lost.store(true, Ordering::Release);
                let _ = tx.try_send(PathBuf::new());
                return;
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            if event.need_rescan() || event.paths.is_empty() {
                lost.store(true, Ordering::Release);
                let _ = tx.try_send(PathBuf::new());
                return;
            }
            for path in event.paths {
                if tx.try_send(path).is_err() {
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
        paths,
        overflow,
        fallback,
        roots,
    })
}

pub struct Watch {
    observer: Observer,
    notifications: Option<Notifications>,
    tick: Instant,
    reconcile: Instant,
    current: Snapshot,
}

impl Observer {
    pub fn watch(mut self) -> Watch {
        // Register before discovery so a concurrent write cannot fall into a startup gap.
        let notifications = subscribe(&self.sources).ok();
        let current = self.snapshot(SystemTime::now());
        Watch {
            observer: self,
            notifications,
            tick: Instant::now(),
            reconcile: Instant::now(),
            current,
        }
    }
}

impl Watch {
    pub fn current(&self) -> &Snapshot {
        &self.current
    }

    pub fn fallback(&self) -> bool {
        self.notifications.as_ref().is_none_or(|n| n.fallback)
    }

    /// Block until a change or a health check. True means replace the consumer's snapshot.
    pub fn wait(&mut self) -> bool {
        let timeout = TICK.saturating_sub(self.tick.elapsed());
        let mut changed = Vec::new();
        let mut reset = false;
        let mut overflow = false;
        if let Some(n) = &self.notifications {
            match n.paths.recv_timeout(timeout) {
                Ok(path) => {
                    changed.push(path);
                    std::thread::sleep(COALESCE);
                    changed.extend(n.paths.try_iter().take(QUEUE));
                    overflow = n.overflow.swap(false, Ordering::AcqRel);
                    changed.sort_unstable();
                    changed.dedup();
                    reset = changed.iter().any(|p| p.as_os_str().is_empty());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(timeout);
                    reset = true;
                }
            }
        } else {
            std::thread::sleep(timeout);
        }
        let tick = self.tick.elapsed() >= TICK;
        if tick {
            self.tick = Instant::now();
            self.observer.codex.invalidate_writers();
        }
        let now = SystemTime::now();
        let reconcile = self.reconcile.elapsed() >= RECONCILE;
        let mut full = overflow || reconcile || (tick && self.fallback());
        if let Some(n) = &self.notifications {
            reset |= n
                .roots
                .iter()
                .any(|(root, present)| *present != (root.is_dir() && !root.is_symlink()));
        }
        reset |= reconcile && self.fallback();
        if reset {
            self.notifications = subscribe(&self.observer.sources).ok();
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
            let next = self.observer.snapshot(now);
            updated |= next.reports != self.current.reports;
            self.current = next;
        } else {
            if tick && matches!(self.observer.sources, Sources::Live { .. }) {
                self.observer.codex.check_cached(&mut changed);
            }
            for report in &mut self.current.reports {
                let next = match (&self.observer.sources, report.provider) {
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
                    _ => continue,
                };
                updated |= *report != next;
                *report = next;
            }
            self.current.observed_at = now;
        }
        updated || reset
    }
}
