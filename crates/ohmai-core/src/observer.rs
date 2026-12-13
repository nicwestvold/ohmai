use crate::{Mode, Snapshot, claude, codex, pi};
use std::{path::PathBuf, time::SystemTime};

/// A replay never consults live defaults, including when only one source is requested.
pub enum Sources {
    Live {
        claude: PathBuf,
        codex: PathBuf,
        pi: PathBuf,
    },
    Replay {
        claude: Option<PathBuf>,
        codex: Option<PathBuf>,
        pi: Option<PathBuf>,
    },
}

pub struct Observer {
    pub(crate) sources: Sources,
    pub(crate) codex: codex::Reader,
    #[cfg(unix)]
    pub(crate) server: Option<PathBuf>,
}

impl Observer {
    pub fn new(mut sources: Sources) -> Self {
        // Native callbacks use absolute paths, including /private/var on macOS.
        // Keep explicit symlink roots intact so the scanner can reject them.
        if let Sources::Live { claude, codex, pi } = &mut sources {
            for root in [claude, codex, pi] {
                if !root.is_symlink()
                    && let Ok(canonical) = root.canonicalize()
                {
                    *root = canonical;
                }
            }
        }
        Self {
            sources,
            codex: codex::Reader::default(),
            #[cfg(unix)]
            server: None,
        }
    }

    /// Opt into status notifications on the configured Codex home's local socket.
    /// This has no effect on snapshots, explicit replay or server lifecycle.
    #[cfg(unix)]
    pub fn with_codex_server(mut self) -> Self {
        if let Sources::Live { codex, .. } = &self.sources {
            self.server = codex
                .parent()
                .map(|home| home.join("app-server-control/app-server-control.sock"));
        }
        self
    }

    pub fn snapshot(&mut self, now: SystemTime) -> Snapshot {
        self.codex.invalidate_writers();
        let (mode, reports) = match &self.sources {
            Sources::Live { claude, codex, pi } => (
                Mode::Live,
                vec![
                    claude::discover(claude),
                    self.codex.discover(codex, now),
                    pi::discover(pi),
                ],
            ),
            Sources::Replay { claude, codex, pi } => {
                let mut reports = Vec::new();
                if let Some(path) = claude {
                    reports.push(claude::scan(path));
                }
                if let Some(path) = codex {
                    reports.push(codex::scan(path));
                }
                if let Some(path) = pi {
                    reports.push(pi::scan(path));
                }
                (Mode::Replay, reports)
            }
        };
        Snapshot {
            mode,
            reports,
            observed_at: now,
        }
    }
}
