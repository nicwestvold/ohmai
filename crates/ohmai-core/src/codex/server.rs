//! Optional local status notifications. No thread reads, resumes or request handling.
//! Socket traffic never queues behind a slow CLI consumer. Keep only current waits.
use crate::{Activity, Liveness, Provider, Report, Turn, scan};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{
    collections::HashMap,
    net::Shutdown,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc::SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, SystemTime},
};
use tungstenite::{Message, client::client_with_config, protocol::WebSocketConfig};

const FRAME: usize = 256 * 1024;
const INIT: &str = r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"ohmai","version":"VERSION"},"capabilities":{"experimentalApi":false,"optOutNotificationMethods":["thread/started"]}}}"#;

#[derive(Deserialize)]
struct Envelope<'a> {
    method: Option<&'a str>,
    #[serde(borrow)]
    params: Option<&'a RawValue>,
    id: Option<&'a RawValue>,
    result: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Change<'a> {
    #[serde(borrow)]
    thread_id: &'a str,
    status: Option<Status<'a>>,
}

#[derive(Deserialize)]
struct Status<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(default, borrow, rename = "activeFlags")]
    flags: Vec<&'a str>,
}

#[derive(Default)]
struct State {
    connected: bool,
    /// Threads waiting on the user, with when the wait began.
    waits: HashMap<String, SystemTime>,
    discovery_attempts: u8,
}

impl State {
    fn notification(&mut self, message: Envelope<'_>) -> Option<bool> {
        let Some(method @ ("thread/status/changed" | "thread/closed")) = message.method else {
            return Some(false);
        };
        let change: Change = serde_json::from_str(message.params?.get()).ok()?;
        let id = change.thread_id;
        if !scan::valid_metadata(id, None) {
            return None;
        }
        let waiting = method != "thread/closed"
            && change.status.is_some_and(|status| {
                status.kind == "active"
                    && status
                        .flags
                        .iter()
                        .any(|flag| matches!(*flag, "waitingOnApproval" | "waitingOnUserInput"))
            });
        if waiting && !self.waits.contains_key(id) {
            if self.waits.len() >= super::MAX_FILES {
                return None;
            }
            self.waits.insert(id.to_owned(), SystemTime::now());
            self.discovery_attempts = 2;
            Some(true)
        } else {
            Some(!waiting && self.waits.remove(id).is_some())
        }
    }
}

pub(crate) struct Listener {
    path: PathBuf,
    state: Arc<Mutex<State>>,
    wake: SyncSender<Option<PathBuf>>,
    worker: Option<(UnixStream, JoinHandle<()>)>,
}

impl Listener {
    pub(crate) fn new(path: PathBuf, wake: SyncSender<Option<PathBuf>>) -> Self {
        let mut this = Self {
            path,
            wake,
            state: Arc::default(),
            worker: None,
        };
        this.retry();
        this
    }

    pub(crate) fn retry(&mut self) {
        if let Some((_, task)) = &self.worker
            && !task.is_finished()
        {
            return;
        }
        self.worker = None;
        if let Some(stream) = local_socket(&self.path)
            && let Ok(stop) = stream.try_clone()
        {
            let state = self.state.clone();
            let wake = self.wake.clone();
            let task = thread::Builder::new()
                .name("codex-status".into())
                .spawn(move || run(stream, &state, &wake));
            if let Ok(task) = task {
                self.worker = Some((stop, task));
            }
        }
    }

    pub(crate) fn connected(&self) -> bool {
        self.state.lock().unwrap().connected
    }

    // A wait can precede the first file notification. Retry once on the next
    // health tick if the writer had not flushed its metadata during discovery.
    pub(crate) fn needs_discovery(&self, report: &Report, tick: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.discovery_attempts == 0 || (state.discovery_attempts == 1 && !tick) {
            return false;
        }
        let missing = state.waits.keys().any(|id| {
            !report
                .sessions
                .iter()
                .any(|row| row.id == *id && matches!(row.turn, Turn::Open | Turn::Unknown))
        });
        if missing {
            state.discovery_attempts -= 1;
        } else {
            state.discovery_attempts = 0;
        }
        missing
    }

    pub(crate) fn apply(&self, report: &mut Report) -> bool {
        if report.provider != Provider::Codex {
            return false;
        }
        let state = self.state.lock().unwrap();
        let mut changed = false;
        for row in &mut report.sessions {
            let wait = state
                .waits
                .get(&row.id)
                .filter(|_| matches!(row.turn, Turn::Open | Turn::Unknown));
            let activity = if let Some(&began) = wait {
                // Waiting since the prompt appeared, not since the turn began.
                changed |= row.activity_since != Some(began);
                row.activity_since = Some(began);
                Activity::Waiting
            } else if row.activity == Activity::Waiting {
                // The next rollout read restores the turn's own start.
                row.activity_since = None;
                // A wait this applied before, now over: back to what the rollout says, as
                // `codex::session` decides it (a finished turn still held open is idle).
                if matches!(row.turn, Turn::Completed | Turn::Interrupted)
                    && row.liveness == Liveness::Alive
                {
                    Activity::Idle
                } else {
                    Activity::Unknown
                }
            } else {
                // The rollout's own reading, such as idle for an open conversation, stays.
                row.activity
            };
            changed |= row.activity != activity;
            row.activity = activity;
        }
        changed
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some((stop, task)) = self.worker.take() {
            let _ = stop.shutdown(Shutdown::Both);
            let _ = task.join();
        }
    }
}

fn local_socket(path: &Path) -> Option<UnixStream> {
    // SAFETY: geteuid has no arguments or preconditions.
    let uid = unsafe { libc::geteuid() };
    let parent = path.parent()?.symlink_metadata().ok()?;
    let link = path.symlink_metadata().ok()?;
    let socket = path.metadata().ok()?;
    if !parent.is_dir()
        || parent.uid() != uid
        || parent.mode() & 0o022 != 0
        || link.uid() != uid
        || !socket.file_type().is_socket()
        || socket.uid() != uid
    {
        return None;
    }
    let stream = UnixStream::connect(path).ok()?;
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        let (mut peer, mut group) = (0, 0);
        // SAFETY: the stream owns a connected socket and both output pointers are valid.
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut peer, &mut group) } != 0
            || peer != uid
        {
            return None;
        }
    }
    Some(stream)
}

fn run(stream: UnixStream, state: &Mutex<State>, wake: &SyncSender<Option<PathBuf>>) {
    listen(stream, state, wake);
    *state.lock().unwrap() = State::default();
    let _ = wake.try_send(None);
}

fn listen(
    stream: UnixStream,
    state: &Mutex<State>,
    wake: &SyncSender<Option<PathBuf>>,
) -> Option<()> {
    let timeout = Some(Duration::from_secs(2));
    stream.set_read_timeout(timeout).ok()?;
    stream.set_write_timeout(timeout).ok()?;
    let config = WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(8192)
        .max_frame_size(Some(FRAME))
        .max_message_size(Some(FRAME));
    // The URL supplies HTTP Upgrade headers only. All I/O uses the Unix stream.
    let (mut socket, _) = client_with_config("ws://localhost/", stream, Some(config)).ok()?;
    socket
        .send(Message::text(INIT.replace("VERSION", crate::VERSION)))
        .ok()?;
    let mut initialized = false;
    loop {
        let frame = socket.read().ok()?;
        let Message::Text(text) = frame else {
            match frame {
                Message::Ping(_) => socket.flush().ok()?,
                Message::Pong(_) => {}
                _ => return None,
            }
            continue;
        };
        let envelope: Envelope = serde_json::from_str(&text).ok()?;
        if !initialized {
            if envelope.method.is_some() {
                continue;
            }
            if envelope.id?.get() != "1" || envelope.result.is_none() {
                return None;
            }
            socket
                .send(Message::text(r#"{"method":"initialized"}"#))
                .ok()?;
            socket.get_ref().set_read_timeout(None).ok()?;
            initialized = true;
            state.lock().unwrap().connected = true;
        } else if !state.lock().unwrap().notification(envelope)? {
            continue;
        }
        // A full queue already guarantees a wake. The consumer reads the latest state.
        let _ = wake.try_send(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    #[test]
    fn a_wait_overlays_the_rollout_reading_and_clearing_restores_it() {
        use crate::{Coverage, Session};
        let (wake, _) = sync_channel(1);
        let listener = Listener::new(PathBuf::from("/nonexistent/ohmai-test.sock"), wake);
        let row = |id: &str, turn, activity, liveness| Session {
            id: id.into(),
            pid: None,
            cwd: None,
            background: false,
            activity,
            liveness,
            turn,
            activity_since: None,
            last_evidence_at: None,
        };
        let mut report = Report {
            provider: Provider::Codex,
            coverage: Coverage::Complete,
            sessions: vec![
                row("open", Turn::Open, Activity::Unknown, Liveness::Alive),
                row("idle", Turn::Completed, Activity::Idle, Liveness::Alive),
            ],
        };
        // No waits: the rollout's reading stands, an open conversation stays idle.
        assert!(!listener.apply(&mut report));
        assert_eq!(report.sessions[1].activity, Activity::Idle);
        listener
            .state
            .lock()
            .unwrap()
            .waits
            .insert("open".into(), SystemTime::UNIX_EPOCH);
        assert!(listener.apply(&mut report));
        assert_eq!(report.sessions[0].activity, Activity::Waiting);
        assert_eq!(
            report.sessions[0].activity_since,
            Some(SystemTime::UNIX_EPOCH)
        );
        // The approval is answered and the turn finishes, still open in Codex.
        listener.state.lock().unwrap().waits.clear();
        report.sessions[0].turn = Turn::Completed;
        assert!(listener.apply(&mut report));
        assert_eq!(report.sessions[0].activity, Activity::Idle);
        assert_eq!(report.sessions[1].activity, Activity::Idle);
    }

    #[test]
    fn waits_are_bounded_and_cleared_by_new_status_or_unload() {
        let mut state = State::default();
        let mut update = |id: usize, method: &str, flags: &str| {
            let json = format!(
                r#"{{"method":"{method}","params":{{"threadId":"{id}","status":{{"type":"active","activeFlags":{flags}}},"preview":"SECRET"}}}}"#
            );
            state.notification(serde_json::from_str(&json).unwrap())
        };
        let change = "thread/status/changed";
        assert_eq!(update(0, change, "[]"), Some(false));
        assert_eq!(update(0, change, r#"["waitingOnApproval"]"#), Some(true));
        assert_eq!(update(0, change, r#"["waitingOnApproval"]"#), Some(false));
        assert_eq!(update(0, change, r#"["newFlag"]"#), Some(true));
        assert_eq!(update(0, change, r#"["waitingOnUserInput"]"#), Some(true));
        assert_eq!(update(0, "thread/closed", "[]"), Some(true));
        for n in 0..super::super::MAX_FILES {
            assert_eq!(update(n, change, r#"["waitingOnApproval"]"#), Some(true));
        }
        assert_eq!(update(100, change, r#"["waitingOnApproval"]"#), None);
        assert_eq!(state.waits.len(), super::super::MAX_FILES);
    }

    #[test]
    fn only_initializes_and_releases_waits_on_disconnect() {
        let (client, server) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let (tx, rx) = sync_channel(4);
        let state = Arc::new(Mutex::new(State::default()));
        let running = state.clone();
        let task = thread::spawn(move || run(client, &running, &tx));
        let mut socket = tungstenite::accept(server).unwrap();
        let init = socket.read().unwrap().into_text().unwrap();
        assert_eq!(init, INIT.replace("VERSION", crate::VERSION));
        socket
            .send(Message::text(r#"{"id":1,"result":{}}"#))
            .unwrap();
        assert_eq!(
            socket.read().unwrap(),
            Message::text(r#"{"method":"initialized"}"#)
        );
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        socket.send(Message::text(r#"{"method":"thread/status/changed","params":{"threadId":"a","status":{"type":"active","activeFlags":["waitingOnApproval"]}}}"#)).unwrap();
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(state.lock().unwrap().waits.contains_key("a"));
        drop(socket);
        task.join().unwrap();
        assert!(!state.lock().unwrap().connected);
        assert!(state.lock().unwrap().waits.is_empty());
    }
}
