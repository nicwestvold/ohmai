//! Bounded live reads. Replay still validates every line in the supplied fixture.
use super::{File, FileInfo, MAX_LINE, Path, Rollout, same_file, unchanged};
use std::{
    hash::{BuildHasher, RandomState},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    sync::LazyLock,
};

const FULL: u64 = 1024 * 1024;
const TAIL: u64 = FULL / 2;
const SAMPLE: usize = 128;
static KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);

/// Size can grow even after a truncate and rewrite. Check both ends of the old
/// extent before reusing its offset. Retain only a process-keyed fingerprint.
fn boundary(file: &mut File, len: u64, remaining: &mut u64) -> Option<u64> {
    let count = len.min((2 * SAMPLE) as u64) as usize;
    *remaining = remaining.checked_sub(count as u64)?;
    let mut bytes = [0; 2 * SAMPLE];
    let first = count.min(SAMPLE);
    file.rewind().ok()?;
    file.read_exact(&mut bytes[..first]).ok()?;
    if count > first {
        file.seek(SeekFrom::Start(len - (count - first) as u64))
            .ok()?;
        file.read_exact(&mut bytes[first..count]).ok()?;
    }
    Some(KEY.hash_one(&bytes[..count]))
}

/// Tail windows to try, smallest first. A turn that has written more than a window since it
/// started leaves no lifecycle event in it, so a wider one is read before giving up.
const WINDOWS: [u64; 3] = [TAIL, 4 * TAIL, 16 * TAIL];

fn sample(file: &mut File, len: u64, remaining: &mut u64) -> Option<Rollout> {
    file.rewind().ok()?;
    let mut header = Vec::new();
    let limit = len.min(MAX_LINE).min(*remaining);
    let mut reader = BufReader::new(file.take(limit));
    let count = reader.read_until(b'\n', &mut header).ok()? as u64;
    *remaining -= limit - reader.into_inner().limit();
    if count == 0 || !header.ends_with(b"\n") {
        return None;
    }
    let mut best = None;
    for window in WINDOWS {
        // A wider window that can't be read (budget, a damaged middle) keeps the narrower one.
        let Some(state) = sample_window(file, len, &header, count, window, remaining) else {
            break;
        };
        let settled = state.turn.is_some() || !state.sampled || state.offset == 0;
        best = Some(state);
        if settled {
            break;
        }
    }
    best
}

fn sample_window(
    file: &mut File,
    len: u64,
    header: &[u8],
    count: u64,
    window: u64,
    remaining: &mut u64,
) -> Option<Rollout> {
    let mut state = Rollout::default();
    state.feed(header)?;
    state.metadata.as_ref()?;
    let start = len.saturating_sub(window);
    if start > count {
        // Seek one byte before the window so an exactly aligned line survives.
        file.seek(SeekFrom::Start(start - 1)).ok()?;
        let limit = len - start + 1;
        *remaining = remaining.checked_sub(limit)?;
        let mut reader = BufReader::new(file.take(limit));
        let skipped = reader.skip_until(b'\n').ok()? as u64;
        state.sampled = true;
        state.offset = start - 1 + skipped;
        if state.offset == len {
            // The window may be inside a single unfinished line. Resample on growth.
            state.offset = 0;
        } else {
            state.feed(&mut reader)?;
        }
        if reader.into_inner().limit() != 0 {
            return None;
        }
    } else {
        read_from_offset(file, len, &mut state, remaining)?;
    }
    Some(state)
}

fn read_from_offset(
    file: &mut File,
    len: u64,
    state: &mut Rollout,
    remaining: &mut u64,
) -> Option<()> {
    let bytes = len.checked_sub(state.offset)?;
    *remaining = remaining.checked_sub(bytes)?;
    file.seek(SeekFrom::Start(state.offset)).ok()?;
    let mut limited = file.take(bytes);
    state.feed(&mut limited)?;
    (limited.limit() == 0).then_some(())
}

pub(super) fn update(
    path: &Path,
    previous: Option<(FileInfo, Rollout)>,
    remaining: &mut u64,
) -> Option<(FileInfo, Rollout)> {
    let mut file = File::open(path).ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() {
        return None;
    }
    let mut state = Rollout::default();
    if let Some((old, cached)) = previous.filter(|(old, _)| same_file(old, &info)) {
        if unchanged(&old, &info) {
            return Some((info, cached));
        }
        if info.len() > old.len()
            && (cached.offset == old.len() || cached.incomplete)
            && boundary(&mut file, old.len(), remaining)? == cached.boundary
        {
            state = cached;
        }
    }
    // Keep an established open turn across an append containing a large record.
    let limit = if state.offset == 0 { FULL } else { MAX_LINE };
    if info.len() - state.offset > limit {
        state = sample(&mut file, info.len(), remaining)?;
    } else {
        read_from_offset(&mut file, info.len(), &mut state, remaining)?;
    }
    state.boundary = boundary(&mut file, info.len(), remaining)?;
    Some((info, state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Coverage, Turn,
        codex::{BYTE_BUDGET, Reader},
    };
    use std::{fs, io::Write, time::SystemTime};

    const META: &str = "{\"type\":\"session_meta\",\"payload\":{\"id\":\"a\"}}\n";
    const START: &str =
        "{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_started\",\"turn_id\":\"a\"}}\n";
    const END: &str =
        "{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\",\"turn_id\":\"a\"}}\n";

    #[test]
    fn large_cold_reads_stay_bounded_and_incremental() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-test.jsonl");
        let mut file = File::create(&path).unwrap();
        file.write_all(META.as_bytes()).unwrap();
        // A sparse middle makes any attempt to parse the skipped bytes fail.
        file.seek(SeekFrom::Start(2 * BYTE_BUDGET)).unwrap();
        writeln!(file).unwrap();
        file.write_all(START.as_bytes()).unwrap();
        file.write_all(&END.as_bytes()[..13]).unwrap();
        let mut budget = TAIL + 16384;
        let first = update(&path, None, &mut budget).unwrap();
        assert!(first.1.sampled && first.1.incomplete);
        assert_eq!(first.1.turn, Some(Turn::Open));
        file.write_all(&END.as_bytes()[13..]).unwrap();
        let mut budget = if cfg!(unix) { 1024 } else { BYTE_BUDGET };
        let second = update(&path, Some(first), &mut budget).unwrap();
        assert_eq!(second.1.turn, Some(Turn::Completed));
        assert!(!second.1.incomplete);
        // The sampled tail shows how the latest turn ended, so the report is complete.
        let report = Reader::default().discover(dir.path(), SystemTime::now());
        assert_eq!(report.coverage, Coverage::Complete);
        assert_eq!(report.sessions[0].turn, Turn::Completed);
    }

    #[test]
    fn a_long_turn_is_found_past_the_first_window() {
        // One turn wrote more than the first tail window since it started.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-test.jsonl");
        let mut file = File::create(&path).unwrap();
        let filler = format!(
            "{{\"type\":\"response_item\",\"payload\":{{\"n\":\"{}\"}}}}\n",
            "x".repeat(1000)
        );
        let fill = |file: &mut File, bytes: u64| {
            for _ in 0..(bytes as usize / filler.len()) {
                file.write_all(filler.as_bytes()).unwrap();
            }
        };
        // Earlier history, then a turn that has written two windows' worth since it started.
        write!(file, "{META}").unwrap();
        fill(&mut file, 6 * TAIL);
        file.write_all(START.as_bytes()).unwrap();
        fill(&mut file, 2 * TAIL);
        let mut budget = BYTE_BUDGET;
        let (_, state) = update(&path, None, &mut budget).unwrap();
        assert!(state.sampled);
        assert_eq!(state.turn, Some(Turn::Open));
        let report = Reader::default().discover(dir.path(), SystemTime::now());
        assert_eq!(report.coverage, Coverage::Complete);
        assert_eq!(report.sessions[0].turn, Turn::Open);
    }

    #[test]
    fn missing_start_in_skipped_history_does_not_invent_activity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-test.jsonl");
        let mut file = File::create(&path).unwrap();
        write!(file, "{META}{START}").unwrap();
        file.seek(SeekFrom::Start(FULL * 2)).unwrap();
        writeln!(file, "\n{{\"type\":\"response_item\",\"payload\":{{}}}}").unwrap();
        let report = Reader::default().discover(dir.path(), SystemTime::now());
        assert_eq!(report.coverage, Coverage::Partial);
        assert_eq!(report.sessions[0].turn, Turn::Unknown);
    }

    #[test]
    fn truncate_and_regrow_between_ticks_or_replace_at_same_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-test.jsonl");
        let mut budget = BYTE_BUDGET;
        fs::write(&path, format!("{META}{START}")).unwrap();
        let first = update(&path, None, &mut budget).unwrap();
        let rewritten = format!("{}{}{}", META.replace("\"a\"", "\"b\""), START, END);
        fs::write(&path, &rewritten).unwrap();
        let second = update(&path, Some(first), &mut budget).unwrap();
        let row = second.1.session(None).unwrap();
        assert_eq!(row.id, "b");
        assert_eq!(row.turn, Turn::Completed);
        let swap = dir.path().join("swap");
        fs::write(&swap, rewritten.replace("\"b\"", "\"c\"")).unwrap();
        File::options()
            .write(true)
            .open(&swap)
            .unwrap()
            .set_modified(second.0.modified().unwrap())
            .unwrap();
        fs::rename(swap, &path).unwrap();
        let third = update(&path, Some(second), &mut budget).unwrap();
        assert_eq!(third.1.session(None).unwrap().id, "c");
    }
}
