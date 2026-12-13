use crate::{
    Agent, Config, Result, Source,
    parser::{Context, Record},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, UNIX_EPOCH},
};
use walkdir::WalkDir;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sources (
    id INTEGER PRIMARY KEY, agent TEXT NOT NULL, root TEXT NOT NULL, seeded INTEGER DEFAULT 0,
    UNIQUE(agent,root)
);
CREATE TABLE IF NOT EXISTS records (
    source INTEGER, key TEXT, session TEXT, project TEXT, model TEXT, ts INTEGER,
    input INTEGER, output INTEGER, cache_read INTEGER, short INTEGER, long INTEGER,
    reasoning INTEGER, cost REAL, PRIMARY KEY(source,key)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS records_time ON records(source,ts);
CREATE TABLE IF NOT EXISTS files (
    source INTEGER, path TEXT, offset INTEGER, modified BLOB, fingerprint BLOB,
    session TEXT, model TEXT, project TEXT, skipped INTEGER, PRIMARY KEY(source,path)
) WITHOUT ROWID;
PRAGMA user_version=1;";
const INSERT: &str = "INSERT INTO records VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)
    ON CONFLICT(source,key) DO UPDATE SET project=excluded.project
    WHERE records.project IS NULL AND excluded.project IS NOT NULL";

pub(crate) struct Ledger {
    pub db: Connection,
    pub sources: Vec<(i64, Source)>,
    seed_failed: bool,
}

impl Ledger {
    pub fn open(config: &Config, agent: Option<Agent>) -> Result<Self> {
        let dir = config.db.parent().unwrap();
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(dir)?;
        if dir.is_symlink() || config.db.is_symlink() {
            return Err("invalid database path".into());
        }
        let mut db = Connection::open(&config.db)?;
        db.busy_timeout(Duration::from_secs(5))?;
        // Two first-time openers can race on the switch to WAL. SQLite can
        // return BUSY here without invoking the connection's busy handler.
        let started = Instant::now();
        loop {
            match db.query_row("PRAGMA journal_mode=WAL", [], |row| row.get::<_, String>(0)) {
                Ok(mode) if mode == "wal" => break,
                Ok(_) => return Err("usage ledger requires WAL".into()),
                Err(e)
                    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                        && started.elapsed() < Duration::from_secs(5) =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e.into()),
            }
        }
        db.execute_batch(
            "PRAGMA synchronous=FULL; PRAGMA cache_size=-1024; PRAGMA trusted_schema=OFF;",
        )?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        match version {
            0 => db.execute_batch(SCHEMA)?,
            1 => (),
            _ => return Err("unsupported database version".into()),
        }
        let mut sources = vec![];
        let mut seed_failed = false;
        for source in &config.sources {
            if agent.is_some_and(|a| a != source.agent) {
                continue;
            }
            let name = source.agent.name();
            let root = source.root.to_str().ok_or("invalid source")?;
            db.execute(
                "INSERT OR IGNORE INTO sources(agent,root) VALUES(?,?)",
                [name, root],
            )?;
            let (id, seeded): (i64, bool) = db.query_row(
                "SELECT id,seeded FROM sources WHERE agent=? AND root=?",
                [name, root],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if source.standard && !seeded && config.app.is_file() {
                seed_failed |= seed(&mut db, &config.app, name, id).is_err();
            }
            sources.push((id, source.clone()));
        }
        Ok(Self {
            db,
            sources,
            seed_failed,
        })
    }

    pub fn backfill(&mut self, stopped: &AtomicBool) -> bool {
        let mut partial = self.seed_failed;
        for (id, source) in &self.sources {
            match source.root.try_exists() {
                Ok(false) => continue,
                Ok(true) if source.root.is_dir() && !source.root.is_symlink() => (),
                _ => {
                    partial = true;
                    continue;
                }
            }
            for entry in WalkDir::new(&source.root)
                .follow_root_links(false)
                .max_open(8)
                .into_iter()
                .filter_entry(|e| {
                    e.depth() == 0 || !e.file_name().as_encoded_bytes().starts_with(b".")
                })
            {
                if stopped.load(Ordering::Acquire) {
                    return true;
                }
                let Ok(entry) = entry else {
                    partial = true;
                    continue;
                };
                if entry.file_type().is_file() && candidate(source.agent, entry.path()) {
                    partial |= import(&mut self.db, *id, source.agent, entry.path(), stopped)
                        .unwrap_or(true);
                }
            }
        }
        partial
    }

    pub fn changed(&mut self, path: &Path, stopped: &AtomicBool) -> bool {
        for (id, source) in &self.sources {
            let Ok(root) = source.root.canonicalize() else {
                continue;
            };
            if let Ok(relative) = path.strip_prefix(root)
                && !source.root.is_symlink()
                && relative
                    .components()
                    .all(|c| !c.as_os_str().as_encoded_bytes().starts_with(b"."))
                && candidate(source.agent, path)
                && path.is_file()
                && !path.is_symlink()
            {
                return import(
                    &mut self.db,
                    *id,
                    source.agent,
                    &source.root.join(relative),
                    stopped,
                )
                .unwrap_or(true);
            }
        }
        false
    }
}

fn candidate(agent: Agent, path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "jsonl")
        && (agent != Agent::Codex
            || path
                .file_name()
                .is_some_and(|n| n.as_encoded_bytes().starts_with(b"rollout-")))
}

// Seed each standard source once from the existing app, including usage whose
// transcript is gone. Never copy Swift cursors or write to the app database.
fn seed(db: &mut Connection, path: &Path, agent: &str, source: i64) -> Result<()> {
    if path.is_symlink() {
        return Err("invalid ledger".into());
    }
    let swift = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    swift.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA cache_size=-512;")?;
    let version: i64 = swift.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != 1 {
        return Err("unsupported ledger".into());
    }
    let mut select = swift.prepare("SELECT dedupe_key, session, model, round(ts*1000), input, output,
        cache_read, cache_write_5m, cache_write_1h, reasoning, recorded_cost FROM usage_records WHERE agent=?")?;
    let mut rows = select.query([agent])?;
    loop {
        let tx = db.transaction()?;
        let mut done = false;
        {
            let mut insert =
                tx.prepare("INSERT OR IGNORE INTO records VALUES(?,?,?,NULL,?,?,?,?,?,?,?,?,?)")?;
            for _ in 0..2048 {
                let Some(row) = rows.next()? else {
                    done = true;
                    break;
                };
                let mut values = vec![rusqlite::types::Value::Integer(source)];
                for i in 0..11 {
                    values.push(row.get(i)?);
                }
                insert.execute(rusqlite::params_from_iter(values))?;
            }
        }
        if done {
            tx.execute("UPDATE sources SET seeded=1 WHERE id=?", [source])?;
        }
        tx.commit()?;
        if done {
            return Ok(());
        }
    }
}

const LINE: u64 = 4 * 1024 * 1024;
const BATCH: u64 = 16 * 1024 * 1024;

#[derive(Default)]
struct Mark {
    offset: u64,
    modified: Vec<u8>,
    fingerprint: Vec<u8>,
    state: Context,
    skipped: bool,
}

// Detect replacement or truncate-and-regrow without persisting raw fragments.
fn fingerprint(file: &mut File, offset: u64) -> Result<Vec<u8>> {
    let mut hash = Sha256::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        hash.update(meta.dev().to_le_bytes());
        hash.update(meta.ino().to_le_bytes());
    }
    let mut bytes = [0; 256];
    let count = offset.min(256) as usize;
    for start in [0, offset - count as u64] {
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut bytes[..count])?;
        hash.update(&bytes[..count]);
    }
    Ok(hash.finalize().to_vec())
}

fn insert(stmt: &mut rusqlite::Statement<'_>, id: i64, ctx: &Context, r: Record) -> Result<()> {
    let [input, output, read, short, long, reasoning] = r.tokens;
    stmt.execute(params![
        id,
        r.key,
        ctx.session,
        ctx.project,
        r.model,
        r.timestamp,
        input,
        output,
        read,
        short,
        long,
        reasoning,
        r.cost
    ])?;
    Ok(())
}

fn stamp(meta: &fs::Metadata) -> Result<Vec<u8>> {
    let mut hash = Sha256::new();
    hash.update(
        meta.modified()?
            .duration_since(UNIX_EPOCH)?
            .as_nanos()
            .to_le_bytes(),
    );
    hash.update(meta.len().to_le_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        hash.update(meta.dev().to_le_bytes());
        hash.update(meta.ino().to_le_bytes());
        hash.update(meta.ctime().to_le_bytes());
        hash.update(meta.ctime_nsec().to_le_bytes());
    }
    Ok(hash.finalize().to_vec())
}

fn cursor(db: &Connection, id: i64, name: &str) -> Result<Mark> {
    let mut select = db.prepare_cached(
        "SELECT offset,modified,fingerprint,session,model,project,skipped FROM files
         WHERE source=? AND path=?",
    )?;
    Ok(select
        .query_row(params![id, name], |r| {
            Ok(Mark {
                offset: r.get::<_, i64>(0)? as u64,
                modified: r.get(1)?,
                fingerprint: r.get(2)?,
                state: Context {
                    session: r.get(3)?,
                    model: r.get(4)?,
                    project: r.get(5)?,
                },
                skipped: r.get(6)?,
            })
        })
        .optional()?
        .unwrap_or_default())
}

// Skip an oversized line in bounded chunks. Leave an unterminated tail pending.
fn skip_tail(reader: &mut impl BufRead, stopped: &AtomicBool) -> Result<Option<u64>> {
    let mut total = 0;
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() || stopped.load(Ordering::Acquire) {
            return Ok(None);
        }
        let newline = memchr::memchr(b'\n', bytes);
        let used = newline.map_or(bytes.len(), |i| i + 1);
        reader.consume(used);
        total += used as u64;
        if newline.is_some() {
            return Ok(Some(total));
        }
    }
}

fn import(
    db: &mut Connection,
    id: i64,
    agent: Agent,
    path: &Path,
    stopped: &AtomicBool,
) -> Result<bool> {
    let name = path.to_str().ok_or("invalid path")?;
    let meta = path.symlink_metadata()?;
    if !meta.is_file() {
        return Err("invalid file".into());
    }
    let old = cursor(db, id, name)?;
    if old.offset == meta.len() && old.modified == stamp(&meta)? {
        return Ok(old.skipped);
    }
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err("invalid file".into());
    }
    let len = meta.len();
    let modified = stamp(&meta)?;
    let mut line = Vec::new();
    loop {
        if stopped.load(Ordering::Acquire) {
            return Ok(true);
        }
        // Another process may have advanced the cursor since the fast path.
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut mark = cursor(&tx, id, name)?;
        if mark.offset == len && mark.modified == modified {
            return Ok(mark.skipped);
        }
        if mark.offset > len && file.metadata()?.len() > len {
            return Ok(true);
        }
        if mark.offset > len
            || (mark.offset > 0
                && (mark.fingerprint != fingerprint(&mut file, mark.offset)?
                    || (mark.offset == len && mark.modified != modified)))
        {
            mark = Mark::default();
        }
        if mark.offset == len {
            return Ok(mark.skipped);
        }
        if mark.offset == 0 && agent == Agent::Pi {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("invalid path")?;
            mark.state.session = stem.rsplit('_').next().unwrap_or(stem).into();
        }
        file.seek(SeekFrom::Start(mark.offset))?;
        let start = mark.offset;
        let mut pending = false;
        {
            let mut reader = BufReader::with_capacity(64 * 1024, (&mut file).take(len - start));
            let mut stmt = tx.prepare_cached(INSERT)?;
            while mark.offset - start < BATCH && mark.offset < len {
                line.clear();
                let mut count = reader.by_ref().take(LINE).read_until(b'\n', &mut line)? as u64;
                if count == 0 {
                    return Err("short read".into());
                }
                if !line.ends_with(b"\n") {
                    if count < LINE {
                        pending = true;
                        break;
                    }
                    let Some(skipped) = skip_tail(&mut reader, stopped)? else {
                        pending = true;
                        break;
                    };
                    count += skipped;
                }
                mark.offset += count;
                if count > LINE {
                    mark.skipped = true;
                    continue;
                }
                match mark.state.parse(agent, &line) {
                    Ok(Some(r)) => insert(&mut stmt, id, &mark.state, r)?,
                    Ok(None) => (),
                    Err(()) => mark.skipped = true,
                }
            }
        }
        if start != mark.offset {
            let fp = fingerprint(&mut file, mark.offset)?;
            tx.execute(
                "INSERT OR REPLACE INTO files VALUES(?,?,?,?,?,?,?,?,?)",
                params![
                    id,
                    name,
                    mark.offset as i64,
                    modified,
                    fp,
                    mark.state.session,
                    mark.state.model,
                    mark.state.project,
                    mark.skipped
                ],
            )?;
        }
        tx.commit()?;
        if pending || mark.offset == len {
            return Ok(mark.skipped || pending);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Period, Query};

    #[test]
    fn reads_swift_history_once_and_fills_missing_project_without_double_counting() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::home(dir.path().into());
        fs::create_dir_all(config.app.parent().unwrap()).unwrap();
        let swift = Connection::open(&config.app).unwrap();
        swift.execute_batch("PRAGMA user_version=1;
            CREATE TABLE usage_records(dedupe_key TEXT PRIMARY KEY, agent TEXT, session TEXT,
            model TEXT, ts REAL, input INTEGER, output INTEGER, cache_read INTEGER,
            cache_write_5m INTEGER, cache_write_1h INTEGER, reasoning INTEGER, recorded_cost REAL);
            INSERT INTO usage_records VALUES ('claude:a','claude','demo','unknown',1609459200,42,1,0,0,0,0,NULL);
            INSERT INTO usage_records VALUES ('pi:s:b','pi','s','test',1609459200,10,0,0,0,0,0,0.05);").unwrap();
        let original = fs::read(&config.app).unwrap();
        let root = &config.sources[0].root;
        fs::create_dir_all(root).unwrap();
        fs::write(root.join("a.jsonl"),r#"{"type":"assistant","sessionId":"demo","cwd":"/demo","timestamp":1609459200000,"message":{"id":"a","model":"unknown","usage":{"input_tokens":42,"output_tokens":1}}}
"#).unwrap();
        let mut query = Query {
            period: Period::Since("2020-01-01".into()),
            ..Default::default()
        };
        let report = config.usage(&query).unwrap();
        assert!(!report.partial);
        assert_eq!(report.total.responses, 2);
        assert_eq!(report.total.tokens, 53);
        assert_eq!(report.total.known_cost_usd, 0.05);
        assert_eq!(fs::read(&config.app).unwrap(), original);
        swift.execute_batch("INSERT INTO usage_records VALUES ('pi:s:c','pi','s','test',1609459200,20,0,0,0,0,0,0.05);").unwrap();
        assert_eq!(config.usage(&query).unwrap().total.tokens, 53);
        query.project = Some("/demo".into());
        assert_eq!(config.usage(&query).unwrap().total.tokens, 43);
    }

    #[test]
    fn incompatible_app_schema_is_partial_and_custom_roots_are_isolated() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::home(dir.path().into());
        fs::create_dir_all(config.app.parent().unwrap()).unwrap();
        Connection::open(&config.app)
            .unwrap()
            .execute_batch("PRAGMA user_version=99")
            .unwrap();
        let query = Query {
            agent: Some(Agent::Pi),
            period: Period::Since("2020-01-01".into()),
            ..Default::default()
        };
        let source = &config.sources[2];
        fs::create_dir_all(&source.root).unwrap();
        fs::write(
            source.root.join("time_id.jsonl"),
            r#"{"type":"usage","id":"a","timestamp":1609459200000,"usage":{"input":12}}
"#,
        )
        .unwrap();
        let report = config.usage(&query).unwrap();
        assert!(report.partial);
        assert_eq!(report.total.tokens, 12);
        config.sources[2].root = dir.path().join("other");
        config.sources[2].standard = false;
        let report = config.usage(&query).unwrap();
        assert!(!report.partial);
        assert_eq!(report.total.tokens, 0);
    }
}
