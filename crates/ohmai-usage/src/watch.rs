//! Usage collection owns a separate, bounded notification queue and a single
//! low-priority worker. Never perform ledger I/O on the session observer.
use crate::{Config, ledger::Ledger};
use notify::{Config as Options, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const CHECK: Duration = Duration::from_secs(5);
const RECONCILE: Duration = Duration::from_secs(300);

pub struct Collector {
    stopped: Arc<AtomicBool>,
    worker: thread::JoinHandle<()>,
}

impl Drop for Collector {
    fn drop(&mut self) {
        // Session shutdown never waits for SQLite, even during catch-up.
        self.stopped.store(true, Ordering::Release);
        self.worker.thread().unpark();
    }
}

pub fn collect(config: Config) -> std::io::Result<Collector> {
    let stopped = Arc::new(AtomicBool::new(false));
    let cancel = stopped.clone();
    let worker = thread::Builder::new()
        .name("ohmai-usage".into())
        .spawn(move || {
            #[cfg(target_os = "macos")]
            // SAFETY: this call changes the scheduling class only for the calling thread.
            unsafe {
                libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0);
            }
            while !cancel.load(Ordering::Acquire) {
                if let Ok(ledger) = Ledger::open(&config, None) {
                    run(ledger, &cancel);
                    return;
                }
                eprintln!("ohmai: usage ledger unavailable, session observation continues");
                thread::park_timeout(Duration::from_secs(60));
            }
        })?;
    Ok(Collector { stopped, worker })
}

fn subscribe(
    roots: &[PathBuf],
    tx: SyncSender<PathBuf>,
    lost: Arc<AtomicBool>,
) -> notify::Result<RecommendedWatcher> {
    let mut watcher = RecommendedWatcher::new(
        move |event: notify::Result<Event>| {
            let Ok(event) = event else {
                lost.store(true, Ordering::Release);
                return;
            };
            if event.need_rescan() {
                lost.store(true, Ordering::Release);
            }
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            for path in event.paths {
                if path.extension().is_some_and(|ext| ext == "jsonl") && tx.try_send(path).is_err()
                {
                    lost.store(true, Ordering::Release);
                    break;
                }
            }
        },
        Options::default().with_follow_symlinks(false),
    )?;
    for root in roots {
        watcher.watch(root, RecursiveMode::Recursive)?;
    }
    Ok(watcher)
}

fn run(mut ledger: Ledger, stopped: &AtomicBool) {
    let (tx, rx) = mpsc::sync_channel::<PathBuf>(64);
    let lost = Arc::new(AtomicBool::new(false));
    let mut watcher = None;
    let mut roots = vec![];
    let mut last = None::<Instant>;
    let mut warned = false;
    while !stopped.load(Ordering::Acquire) {
        let available: Vec<_> = ledger
            .sources
            .iter()
            .filter(|(_, s)| s.root.is_dir() && !s.root.is_symlink())
            .map(|(_, s)| s.root.canonicalize().unwrap_or_else(|_| s.root.clone()))
            .collect();
        let reset = last.is_none() || available != roots;
        if reset || watcher.is_none() {
            roots = available;
            watcher = subscribe(&roots, tx.clone(), lost.clone()).ok();
        }
        let interval = if watcher.is_some() && !lost.load(Ordering::Acquire) {
            RECONCILE
        } else {
            Duration::from_secs(30)
        };
        if reset || last.is_none_or(|t| t.elapsed() >= interval) {
            lost.store(false, Ordering::Release);
            let partial = ledger.backfill(stopped);
            if partial && !warned {
                eprintln!("ohmai: usage history incomplete, session observation continues");
            }
            warned = partial;
            last = Some(Instant::now());
        }
        if let Ok(path) = rx.recv_timeout(CHECK) {
            thread::sleep(Duration::from_millis(300));
            let mut batch = vec![path];
            batch.extend(rx.try_iter().take(64));
            batch.sort_unstable();
            batch.dedup();
            for path in batch {
                if ledger.changed(&path, stopped) {
                    lost.store(true, Ordering::Release);
                }
            }
        }
    }
}
