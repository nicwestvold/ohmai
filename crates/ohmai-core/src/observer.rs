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
    codex: codex::Reader,
}

impl Observer {
    pub fn new(sources: Sources) -> Self {
        Self {
            sources,
            codex: codex::Reader::default(),
        }
    }

    pub fn snapshot(&mut self, now: SystemTime) -> Snapshot {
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
