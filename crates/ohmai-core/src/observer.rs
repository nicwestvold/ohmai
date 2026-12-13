use crate::{Mode, Snapshot, claude, codex};
use std::{path::PathBuf, time::SystemTime};

/// A replay never consults live defaults, including when only one source is requested.
pub enum Sources {
    Live {
        claude: PathBuf,
        codex: PathBuf,
    },
    Replay {
        claude: Option<PathBuf>,
        codex: Option<PathBuf>,
    },
}

pub struct Observer {
    pub(crate) sources: Sources,
    pub(crate) codex: codex::Reader,
}

impl Observer {
    pub fn new(mut sources: Sources) -> Self {
        // Native callbacks use absolute paths, including /private/var on macOS.
        // Keep explicit symlink roots intact so the scanner can reject them.
        if let Sources::Live { claude, codex } = &mut sources {
            for root in [claude, codex] {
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
        }
    }

    pub fn snapshot(&mut self, now: SystemTime) -> Snapshot {
        self.codex.invalidate_writers();
        let (mode, reports) = match &self.sources {
            Sources::Live { claude, codex } => (
                Mode::Live,
                vec![claude::discover(claude), self.codex.discover(codex, now)],
            ),
            Sources::Replay { claude, codex } => {
                let mut reports = Vec::new();
                if let Some(path) = claude {
                    reports.push(claude::scan(path));
                }
                if let Some(path) = codex {
                    reports.push(codex::scan(path));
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
