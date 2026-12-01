use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use prost::Message;
use proto::worker::WorkerMessage;
use tracing::{info, warn};

const MAX_ENTRIES: usize = 10_000;
const MAX_LIVE_BYTES: usize = 256 * 1024 * 1024;
// Keep in sync with the backend's processed_results retention.
const MAX_AGE: Duration = Duration::from_secs(24 * 3600);
const COMPACT_RECORDS: u64 = 20_000;
const COMPACT_BYTES: u64 = 128 * 1024 * 1024;
const JOURNAL_RETRY_DELAY: Duration = Duration::from_secs(5);
const MAX_ID_LEN: usize = 1024;
const MAX_PAYLOAD_LEN: usize = 16 * 1024 * 1024;

const OP_PUT: u8 = 1;
const OP_ACK: u8 = 2;

struct Entry {
    msg: Arc<WorkerMessage>,
    created: SystemTime,
    last_sent: SystemTime,
    size: usize,
    journaled: bool,
}

impl Entry {
    fn expired(&self, now: SystemTime) -> bool {
        now.duration_since(self.created).unwrap_or_default() > MAX_AGE
    }
}

#[derive(Default)]
struct Entries {
    map: HashMap<String, Entry>,
    bytes: usize,
}

impl Entries {
    fn insert(&mut self, id: String, entry: Entry) {
        self.bytes += entry.size;
        if let Some(previous) = self.map.insert(id, entry) {
            self.bytes -= previous.size;
        }
    }

    fn remove(&mut self, id: &str) -> bool {
        match self.map.remove(id) {
            Some(entry) => {
                self.bytes -= entry.size;
                true
            }
            None => false,
        }
    }

    fn evict_for(&mut self, id: &str, size: usize) -> Vec<String> {
        let mut evicted = Vec::new();
        if self.map.contains_key(id) {
            return evicted;
        }
        while !self.map.is_empty()
            && (self.map.len() >= MAX_ENTRIES || self.bytes + size > MAX_LIVE_BYTES)
        {
            let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, e)| e.created)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            self.remove(&oldest);
            evicted.push(oldest);
        }
        evicted
    }
}

struct Log {
    file: File,
    len: u64,
    records_since_compact: u64,
    bytes_since_compact: u64,
    needs_rewrite: bool,
}

impl Log {
    fn append(
        &mut self,
        op: u8,
        created: u64,
        id: &str,
        payload: &[u8],
        sync: bool,
    ) -> io::Result<()> {
        if self.needs_rewrite {
            return Err(io::Error::other("journal needs a rewrite"));
        }
        let record = encode_record(op, created, id, payload);
        let written = self
            .file
            .write_all(&record)
            .and_then(|()| if sync { self.file.sync_data() } else { Ok(()) });
        if let Err(e) = written {
            // A torn record would hide everything appended after it from replay.
            self.needs_rewrite = self.file.set_len(self.len).is_err();
            return Err(e);
        }
        self.len += record.len() as u64;
        self.records_since_compact += 1;
        self.bytes_since_compact += record.len() as u64;
        Ok(())
    }

    fn append_ack(&mut self, id: &str) {
        if let Err(e) = self.append(OP_ACK, 0, id, &[], false) {
            self.needs_rewrite = true;
            warn!("outbox: failed to record removal of {id}: {e}");
        }
    }
}

struct Inner {
    path: PathBuf,
    // Take the log lock before changing which entries are pending.
    entries: Mutex<Entries>,
    log: Mutex<Log>,
    evicted: AtomicU64,
    expired: AtomicU64,
}

#[derive(Clone)]
pub struct Outbox {
    inner: Arc<Inner>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutboxStats {
    pub pending: usize,
    pub bytes: usize,
    pub evicted: u64,
    pub expired: u64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Outbox {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let loaded = load_entries(&path);
        if loaded.corrupt {
            preserve_corrupt_log(&path);
        }
        let count = loaded.entries.map.len();
        let snapshot: Vec<_> = loaded
            .entries
            .map
            .iter()
            .map(|(id, e)| (id.clone(), e.created, e.msg.clone()))
            .collect();
        let log = compact_to_disk(&path, &snapshot)?;
        if count > 0 {
            info!(
                "outbox: recovered {count} pending scan result(s) from {}",
                path.display()
            );
        }
        Ok(Self {
            inner: Arc::new(Inner {
                path,
                entries: Mutex::new(loaded.entries),
                log: Mutex::new(log),
                evicted: AtomicU64::new(0),
                expired: AtomicU64::new(0),
            }),
        })
    }

    pub async fn add(&self, id: &str, msg: WorkerMessage) {
        let inner = self.inner.clone();
        let id = id.to_string();
        // Runs to completion even if the calling task is cancelled.
        if let Err(e) = tokio::task::spawn_blocking(move || inner.add(&id, msg)).await {
            warn!("outbox: add task failed: {e}");
        }
    }

    pub async fn ack(&self, id: &str) {
        let inner = self.inner.clone();
        let id = id.to_string();
        if let Err(e) = tokio::task::spawn_blocking(move || inner.ack(&id)).await {
            warn!("outbox: ack task failed: {e}");
        }
    }

    pub async fn due_ids(&self, resend_after: Option<Duration>) -> Vec<String> {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || inner.due_ids(resend_after))
            .await
            .unwrap_or_default()
    }

    pub async fn maintain_journal(&self) {
        loop {
            tokio::time::sleep(JOURNAL_RETRY_DELAY).await;
            let inner = self.inner.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || inner.retry_journal()).await {
                warn!("outbox: journal retry task failed: {e}");
            }
        }
    }

    pub fn message(&self, id: &str) -> Option<Arc<WorkerMessage>> {
        lock(&self.inner.entries).map.get(id).map(|e| e.msg.clone())
    }

    pub fn stats(&self) -> OutboxStats {
        let (pending, bytes) = {
            let entries = lock(&self.inner.entries);
            (entries.map.len(), entries.bytes)
        };
        OutboxStats {
            pending,
            bytes,
            evicted: self.inner.evicted.load(Ordering::Relaxed),
            expired: self.inner.expired.load(Ordering::Relaxed),
        }
    }
}

impl Inner {
    fn add(&self, id: &str, msg: WorkerMessage) {
        let now = SystemTime::now();
        let bytes = msg.encode_to_vec();
        let mut log = lock(&self.log);
        let evicted = {
            let mut entries = lock(&self.entries);
            let evicted = entries.evict_for(id, bytes.len());
            entries.insert(
                id.to_string(),
                Entry {
                    msg: Arc::new(msg),
                    created: now,
                    last_sent: now,
                    size: bytes.len(),
                    journaled: false,
                },
            );
            evicted
        };
        if !evicted.is_empty() {
            self.evicted
                .fetch_add(evicted.len() as u64, Ordering::Relaxed);
            warn!(
                "outbox: full; dropped {} oldest un-acked result(s)",
                evicted.len()
            );
        }

        for id in evicted {
            log.append_ack(&id);
        }
        match log.append(OP_PUT, unix_secs(now), id, &bytes, true) {
            Ok(()) => {
                lock(&self.entries)
                    .map
                    .get_mut(id)
                    .expect("entry is pending while the log is locked")
                    .journaled = true;
            }
            Err(e) => warn!("outbox: failed to persist result {id}: {e}"),
        }
        self.maybe_compact(&mut log);
    }

    fn ack(&self, id: &str) {
        let mut log = lock(&self.log);
        if !lock(&self.entries).remove(id) {
            return;
        }
        // No fsync: a lost ack only causes a replay, which the backend deduplicates.
        log.append_ack(id);
        self.maybe_compact(&mut log);
    }

    fn due_ids(&self, resend_after: Option<Duration>) -> Vec<String> {
        let now = SystemTime::now();
        let mut has_expired = false;
        let mut due = Vec::new();
        for (id, entry) in &mut lock(&self.entries).map {
            if entry.expired(now) {
                has_expired = true;
                continue;
            }
            let is_due = resend_after.is_none_or(|after| {
                now.duration_since(entry.last_sent).unwrap_or_default() >= after
            });
            if is_due {
                entry.last_sent = now;
                due.push(id.clone());
            }
        }
        if has_expired {
            let mut log = lock(&self.log);
            if self.expire(&mut log, now) {
                self.maybe_compact(&mut log);
            }
        }
        due
    }

    fn expire(&self, log: &mut Log, now: SystemTime) -> bool {
        let expired = {
            let mut entries = lock(&self.entries);
            let expired: Vec<String> = entries
                .map
                .iter()
                .filter(|(_, e)| e.expired(now))
                .map(|(id, _)| id.clone())
                .collect();
            for id in &expired {
                entries.remove(id);
            }
            expired
        };
        if expired.is_empty() {
            return false;
        }
        self.expired
            .fetch_add(expired.len() as u64, Ordering::Relaxed);
        warn!(
            "outbox: gave up on {} result(s) un-acked for > {}h",
            expired.len(),
            MAX_AGE.as_secs() / 3600
        );
        for id in expired {
            log.append_ack(&id);
        }
        true
    }

    fn retry_journal(&self) {
        let mut log = lock(&self.log);
        if log.needs_rewrite || lock(&self.entries).map.values().any(|e| !e.journaled) {
            self.compact(&mut log);
        }
    }

    fn maybe_compact(&self, log: &mut Log) {
        if log.records_since_compact <= COMPACT_RECORDS && log.bytes_since_compact <= COMPACT_BYTES
        {
            return;
        }
        self.compact(log);
    }

    fn compact(&self, log: &mut Log) {
        self.expire(log, SystemTime::now());
        let snapshot: Vec<_> = lock(&self.entries)
            .map
            .iter()
            .map(|(id, e)| (id.clone(), e.created, e.msg.clone()))
            .collect();
        match compact_to_disk(&self.path, &snapshot) {
            Ok(fresh) => {
                *log = fresh;
                for entry in lock(&self.entries).map.values_mut() {
                    entry.journaled = true;
                }
            }
            Err(e) => {
                // Back off so a persistent failure isn't retried on every append.
                log.records_since_compact = 0;
                log.bytes_since_compact = 0;
                warn!("outbox: compaction failed: {e}");
            }
        }
    }
}

fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn compact_to_disk(
    path: &Path,
    entries: &[(String, SystemTime, Arc<WorkerMessage>)],
) -> io::Result<Log> {
    let tmp = path.with_extension("log.tmp");
    let mut len = 0u64;
    {
        let mut f = File::create(&tmp)?;
        for (id, created, msg) in entries {
            let record = encode_record(OP_PUT, unix_secs(*created), id, &msg.encode_to_vec());
            f.write_all(&record)?;
            len += record.len() as u64;
        }
        f.sync_all()?;
    }
    let file = OpenOptions::new().append(true).open(&tmp)?;
    fs::rename(&tmp, path)?;
    if let Some(Ok(dir)) = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map(File::open)
    {
        let _ = dir.sync_all();
    }
    Ok(Log {
        file,
        len,
        records_since_compact: 0,
        bytes_since_compact: 0,
        needs_rewrite: false,
    })
}

// Layout: [op:u8][created_secs:u64le][id_len:u32le][id][payload_len:u32le][payload]
fn encode_record(op: u8, created_secs: u64, id: &str, payload: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(1 + 8 + 4 + id.len() + 4 + payload.len());
    buf.push(op);
    buf.extend_from_slice(&created_secs.to_le_bytes());
    buf.extend_from_slice(&(id.len() as u32).to_le_bytes());
    buf.extend_from_slice(id.as_bytes());
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    buf.extend_from_slice(payload);
    buf
}

type Record = (u8, SystemTime, String, Vec<u8>);

struct Loaded {
    entries: Entries,
    corrupt: bool,
}

fn load_entries(path: &Path) -> Loaded {
    let mut loaded = Loaded {
        entries: Entries::default(),
        corrupt: false,
    };
    let Ok(file) = File::open(path) else {
        return loaded;
    };
    let mut reader = BufReader::new(file);
    loop {
        match read_record(&mut reader) {
            Ok(Some(record)) => apply_record(&mut loaded.entries, record),
            Ok(None) => break,
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => {
                warn!("outbox: ignoring torn record at end of log");
                break;
            }
            Err(e) => {
                warn!("outbox: log corrupt, stopping replay: {e}");
                loaded.corrupt = true;
                break;
            }
        }
    }
    loaded
}

fn apply_record(entries: &mut Entries, (op, created, id, payload): Record) {
    match op {
        OP_PUT => match WorkerMessage::decode(&payload[..]) {
            Ok(msg) => entries.insert(
                id,
                Entry {
                    msg: Arc::new(msg),
                    created,
                    last_sent: UNIX_EPOCH,
                    size: payload.len(),
                    journaled: true,
                },
            ),
            Err(e) => warn!("outbox: skipping undecodable record {id}: {e}"),
        },
        OP_ACK => {
            entries.remove(&id);
        }
        other => warn!("outbox: unknown record op {other}; skipping"),
    }
}

fn preserve_corrupt_log(path: &Path) {
    let backup = path.with_extension("log.corrupt");
    match fs::copy(path, &backup) {
        Ok(_) => warn!("outbox: kept corrupt log at {}", backup.display()),
        Err(e) => warn!("outbox: could not keep corrupt log: {e}"),
    }
}

fn read_record<R: Read>(r: &mut R) -> io::Result<Option<Record>> {
    let mut op = [0u8; 1];
    match r.read_exact(&mut op) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }

    let mut secs = [0u8; 8];
    r.read_exact(&mut secs)?;
    let created = UNIX_EPOCH
        .checked_add(Duration::from_secs(u64::from_le_bytes(secs)))
        .ok_or_else(|| invalid("timestamp out of range"))?;

    let id = read_len_prefixed(r, MAX_ID_LEN)?;
    let id = String::from_utf8(id).map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
    let payload = read_len_prefixed(r, MAX_PAYLOAD_LEN)?;

    Ok(Some((op[0], created, id, payload)))
}

fn read_len_prefixed<R: Read>(r: &mut R, max: usize) -> io::Result<Vec<u8>> {
    let mut lenbuf = [0u8; 4];
    r.read_exact(&mut lenbuf)?;
    let len = u32::from_le_bytes(lenbuf) as usize;
    if len > max {
        return Err(invalid("record length out of range"));
    }
    let mut buf = Vec::new();
    r.take(len as u64).read_to_end(&mut buf)?;
    if buf.len() != len {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(buf)
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::worker::{ScanResult, ServerOffline, scan_result, worker_message};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("outbox-test-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn log(&self) -> PathBuf {
            self.0.join("outbox.log")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn msg(id: &str) -> WorkerMessage {
        WorkerMessage {
            kind: Some(worker_message::Kind::Result(ScanResult {
                outcome: Some(scan_result::Outcome::Offline(ServerOffline {
                    ip: "8.8.8.8".into(),
                })),
                result_id: id.into(),
            })),
        }
    }

    fn put(path: &Path, id: &str, created: u64) {
        let record = encode_record(OP_PUT, created, id, &msg(id).encode_to_vec());
        let mut f = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .unwrap();
        f.write_all(&record).unwrap();
    }

    fn append_raw(path: &Path, bytes: &[u8]) {
        let mut f = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .unwrap();
        f.write_all(bytes).unwrap();
    }

    fn now_secs() -> u64 {
        unix_secs(SystemTime::now())
    }

    fn block_appends(outbox: &Outbox) {
        lock(&outbox.inner.log).file = File::open(&outbox.inner.path).unwrap();
    }

    #[tokio::test]
    async fn failed_put_replays_live_and_survives_reopen_after_retry() {
        let dir = TempDir::new();
        let path = dir.log();
        let outbox = Outbox::open(&path).unwrap();
        let tmp = path.with_extension("log.tmp");
        fs::create_dir(&tmp).unwrap();
        block_appends(&outbox);

        outbox.add("a", msg("a")).await;
        assert_eq!(outbox.stats().pending, 1);
        assert_eq!(outbox.due_ids(None).await, ["a"]);
        assert_eq!(*outbox.message("a").unwrap(), msg("a"));
        outbox.inner.retry_journal();
        assert!(!lock(&outbox.inner.entries).map["a"].journaled);
        assert!(load_entries(&path).entries.map.is_empty());

        fs::remove_dir(&tmp).unwrap();
        {
            let mut log = lock(&outbox.inner.log);
            log.file = OpenOptions::new().append(true).open(&path).unwrap();
            log.needs_rewrite = false;
        }
        outbox.inner.retry_journal();
        assert!(lock(&outbox.inner.entries).map["a"].journaled);
        drop(outbox);

        let reopened = Outbox::open(&path).unwrap();
        assert_eq!(*reopened.message("a").unwrap(), msg("a"));
    }

    #[test]
    fn retry_excludes_acked_entries_after_append_failure() {
        let dir = TempDir::new();
        let path = dir.log();
        let outbox = Outbox::open(&path).unwrap();
        outbox.inner.add("replaced", msg("original"));
        outbox.inner.add("pending", msg("pending"));
        block_appends(&outbox);
        outbox.inner.add("replaced", msg("replacement"));
        outbox.inner.ack("replaced");
        assert!(load_entries(&path).entries.map.contains_key("replaced"));

        outbox.inner.retry_journal();
        drop(outbox);

        let reopened = Outbox::open(&path).unwrap();
        assert!(reopened.message("replaced").is_none());
        assert_eq!(*reopened.message("pending").unwrap(), msg("pending"));
    }

    #[test]
    fn ack_during_journal_rewrite_removes_the_retried_put() {
        let dir = TempDir::new();
        let outbox = Outbox::open(dir.log()).unwrap();
        block_appends(&outbox);
        outbox.inner.add("a", msg("a"));
        let started = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let mut log = lock(&outbox.inner.log);
            scope.spawn(|| {
                started.wait();
                outbox.inner.ack("a");
            });
            started.wait();
            outbox.inner.compact(&mut log);
            assert!(load_entries(&dir.log()).entries.map.contains_key("a"));
        });
        assert!(outbox.message("a").is_none());
        drop(outbox);

        assert!(Outbox::open(dir.log()).unwrap().message("a").is_none());
    }

    #[test]
    fn retry_excludes_expired_and_evicted_entries() {
        let dir = TempDir::new();
        let outbox = Outbox::open(dir.log()).unwrap();
        outbox.inner.add("evicted", msg("evicted"));
        block_appends(&outbox);
        outbox.inner.add("expired", msg("expired"));
        {
            let mut entries = lock(&outbox.inner.entries);
            let evicted = entries.map.get_mut("evicted").unwrap();
            evicted.created = UNIX_EPOCH;
            evicted.size = MAX_LIVE_BYTES;
            entries.map.get_mut("expired").unwrap().created =
                SystemTime::now() - MAX_AGE - Duration::from_secs(60);
            entries.bytes = entries.map.values().map(|e| e.size).sum();
        }
        outbox.inner.add("pending", msg("pending"));
        outbox.inner.retry_journal();
        assert_eq!(outbox.stats().evicted, 1);
        assert_eq!(outbox.stats().expired, 1);
        drop(outbox);

        let reopened = Outbox::open(dir.log()).unwrap();
        assert!(reopened.message("evicted").is_none());
        assert!(reopened.message("expired").is_none());
        assert_eq!(*reopened.message("pending").unwrap(), msg("pending"));
    }

    #[tokio::test]
    async fn pending_results_survive_reopen() {
        let dir = TempDir::new();
        let outbox = Outbox::open(dir.log()).unwrap();
        outbox.add("a", msg("a")).await;
        outbox.add("b", msg("b")).await;
        outbox.ack("a").await;
        drop(outbox);

        let reopened = Outbox::open(dir.log()).unwrap();
        assert_eq!(reopened.stats().pending, 1);
        assert_eq!(*reopened.message("b").unwrap(), msg("b"));
        assert!(reopened.message("a").is_none());
    }

    #[tokio::test]
    async fn ack_of_unknown_id_is_a_noop() {
        let dir = TempDir::new();
        let outbox = Outbox::open(dir.log()).unwrap();
        outbox.ack("missing").await;
        assert_eq!(outbox.stats().pending, 0);
    }

    #[tokio::test]
    async fn re_adding_an_id_does_not_double_count_bytes() {
        let dir = TempDir::new();
        let outbox = Outbox::open(dir.log()).unwrap();
        outbox.add("a", msg("a")).await;
        let once = outbox.stats().bytes;
        outbox.add("a", msg("a")).await;
        assert_eq!(outbox.stats().bytes, once);
        assert_eq!(outbox.stats().pending, 1);
    }

    #[tokio::test]
    async fn sweep_only_returns_entries_past_resend_window() {
        let dir = TempDir::new();
        let outbox = Outbox::open(dir.log()).unwrap();
        outbox.add("a", msg("a")).await;
        assert!(
            outbox
                .due_ids(Some(Duration::from_secs(60)))
                .await
                .is_empty()
        );
        assert_eq!(outbox.due_ids(Some(Duration::ZERO)).await, vec!["a"]);
        assert_eq!(outbox.due_ids(None).await, vec!["a"]);
    }

    #[tokio::test]
    async fn recovered_entries_are_due_immediately() {
        let dir = TempDir::new();
        put(&dir.log(), "a", now_secs());
        let outbox = Outbox::open(dir.log()).unwrap();
        assert_eq!(
            outbox.due_ids(Some(Duration::from_secs(60))).await,
            vec!["a"]
        );
    }

    #[tokio::test]
    async fn expired_entries_are_dropped_durably() {
        let dir = TempDir::new();
        put(&dir.log(), "old", now_secs() - MAX_AGE.as_secs() - 10);
        put(&dir.log(), "new", now_secs());
        let outbox = Outbox::open(dir.log()).unwrap();
        assert_eq!(outbox.due_ids(None).await, vec!["new"]);
        assert_eq!(outbox.stats().expired, 1);
        drop(outbox);
        let reopened = Outbox::open(dir.log()).unwrap();
        assert!(reopened.message("old").is_none());
    }

    #[tokio::test]
    async fn oldest_entry_is_evicted_when_full() {
        let mut entries = Entries::default();
        for i in 0..MAX_ENTRIES {
            entries.insert(
                format!("id{i}"),
                Entry {
                    msg: Arc::new(msg("x")),
                    created: UNIX_EPOCH + Duration::from_secs(i as u64 + 1),
                    last_sent: UNIX_EPOCH,
                    size: 1,
                    journaled: true,
                },
            );
        }
        assert_eq!(entries.evict_for("new", 1), vec!["id0".to_string()]);
        assert_eq!(entries.map.len(), MAX_ENTRIES - 1);
        assert!(entries.evict_for("id1", 1).is_empty());
    }

    #[test]
    fn byte_budget_evicts_too() {
        let mut entries = Entries::default();
        for (i, id) in ["a", "b"].iter().enumerate() {
            entries.insert(
                id.to_string(),
                Entry {
                    msg: Arc::new(msg("x")),
                    created: UNIX_EPOCH + Duration::from_secs(i as u64 + 1),
                    last_sent: UNIX_EPOCH,
                    size: MAX_LIVE_BYTES / 2,
                    journaled: true,
                },
            );
        }
        assert_eq!(entries.evict_for("c", 16), vec!["a".to_string()]);
    }

    #[test]
    fn torn_tail_keeps_earlier_records() {
        let dir = TempDir::new();
        put(&dir.log(), "a", now_secs());
        let record = encode_record(OP_PUT, now_secs(), "b", &msg("b").encode_to_vec());
        append_raw(&dir.log(), &record[..record.len() - 3]);
        let outbox = Outbox::open(dir.log()).unwrap();
        assert_eq!(outbox.stats().pending, 1);
        assert!(!dir.log().with_extension("log.corrupt").exists());
    }

    #[test]
    fn huge_length_prefix_does_not_allocate_and_is_preserved() {
        let dir = TempDir::new();
        put(&dir.log(), "a", now_secs());
        let mut bad = vec![OP_PUT];
        bad.extend_from_slice(&0u64.to_le_bytes());
        bad.extend_from_slice(&u32::MAX.to_le_bytes());
        append_raw(&dir.log(), &bad);
        let outbox = Outbox::open(dir.log()).unwrap();
        assert_eq!(outbox.stats().pending, 1);
        assert!(dir.log().with_extension("log.corrupt").exists());
    }

    #[test]
    fn out_of_range_timestamp_does_not_panic() {
        let dir = TempDir::new();
        let record = encode_record(OP_PUT, u64::MAX, "a", &msg("a").encode_to_vec());
        append_raw(&dir.log(), &record);
        assert_eq!(Outbox::open(dir.log()).unwrap().stats().pending, 0);
    }

    #[test]
    fn undecodable_payload_is_skipped_but_replay_continues() {
        let dir = TempDir::new();
        append_raw(
            &dir.log(),
            &encode_record(OP_PUT, now_secs(), "bad", &[0xff, 0xff]),
        );
        put(&dir.log(), "good", now_secs());
        let outbox = Outbox::open(dir.log()).unwrap();
        assert!(outbox.message("bad").is_none());
        assert!(outbox.message("good").is_some());
    }

    #[test]
    fn unknown_op_is_skipped() {
        let dir = TempDir::new();
        append_raw(&dir.log(), &encode_record(9, 0, "x", &[]));
        put(&dir.log(), "good", now_secs());
        assert_eq!(Outbox::open(dir.log()).unwrap().stats().pending, 1);
    }

    #[tokio::test]
    async fn compaction_keeps_live_entries_and_later_acks() {
        let dir = TempDir::new();
        let outbox = Outbox::open(dir.log()).unwrap();
        outbox.add("a", msg("a")).await;
        outbox.add("b", msg("b")).await;
        {
            let mut log = lock(&outbox.inner.log);
            log.records_since_compact = COMPACT_RECORDS + 1;
            outbox.inner.maybe_compact(&mut log);
            assert_eq!(log.records_since_compact, 0);
        }
        outbox.ack("a").await;
        outbox.add("c", msg("c")).await;
        drop(outbox);
        let reopened = Outbox::open(dir.log()).unwrap();
        assert!(reopened.message("a").is_none());
        assert!(reopened.message("b").is_some());
        assert!(reopened.message("c").is_some());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_adds_and_acks_stay_consistent() {
        let dir = TempDir::new();
        let outbox = Outbox::open(dir.log()).unwrap();
        let mut tasks = tokio::task::JoinSet::new();
        for i in 0..64 {
            let outbox = outbox.clone();
            tasks.spawn(async move {
                let id = format!("id{i}");
                outbox.add(&id, msg(&id)).await;
                if i % 2 == 0 {
                    outbox.ack(&id).await;
                }
            });
        }
        while tasks.join_next().await.is_some() {}
        assert_eq!(outbox.stats().pending, 32);
        drop(outbox);
        assert_eq!(Outbox::open(dir.log()).unwrap().stats().pending, 32);
    }

    #[tokio::test]
    async fn cancelled_add_still_persists() {
        let dir = TempDir::new();
        let outbox = Outbox::open(dir.log()).unwrap();
        let task = tokio::spawn({
            let outbox = outbox.clone();
            async move { outbox.add("a", msg("a")).await }
        });
        tokio::task::yield_now().await;
        task.abort();
        for _ in 0..200 {
            if outbox.stats().pending == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(outbox.stats().pending, 1);
    }
}
