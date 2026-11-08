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
const MAX_ID_LEN: usize = 1024;
const MAX_PAYLOAD_LEN: usize = 16 * 1024 * 1024;

const OP_PUT: u8 = 1;
const OP_ACK: u8 = 2;

struct Entry {
    msg: Arc<WorkerMessage>,
    created: SystemTime,
    last_sent: SystemTime,
    size: usize,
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
        let record = encode_record(op, created, id, payload);
        let written = self
            .file
            .write_all(&record)
            .and_then(|()| if sync { self.file.sync_data() } else { Ok(()) });
        if let Err(e) = written {
            // A torn record would hide everything appended after it from replay.
            let _ = self.file.set_len(self.len);
            return Err(e);
        }
        self.len += record.len() as u64;
        self.records_since_compact += 1;
        self.bytes_since_compact += record.len() as u64;
        Ok(())
    }

    fn append_acks(&mut self, ids: &[String]) {
        for id in ids {
            if let Err(e) = self.append(OP_ACK, 0, id, &[], false) {
                warn!("outbox: failed to record removal of {id}: {e}");
            }
        }
    }
}

struct Inner {
    path: PathBuf,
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

        let mut log = lock(&self.log);
        log.append_acks(&evicted);
        if let Err(e) = log.append(OP_PUT, unix_secs(now), id, &bytes, true) {
            warn!("outbox: failed to persist result {id}: {e}");
        }
        self.maybe_compact(&mut log);
    }

    fn ack(&self, id: &str) {
        if !lock(&self.entries).remove(id) {
            return;
        }
        let mut log = lock(&self.log);
        // No fsync: a lost ack only causes a replay, which the backend deduplicates.
        if let Err(e) = log.append(OP_ACK, 0, id, &[], false) {
            warn!("outbox: failed to record ack of {id}: {e}");
        }
        self.maybe_compact(&mut log);
    }

    fn due_ids(&self, resend_after: Option<Duration>) -> Vec<String> {
        let now = SystemTime::now();
        let (expired, due) = {
            let mut entries = lock(&self.entries);
            let expired: Vec<String> = entries
                .map
                .iter()
                .filter(|(_, e)| now.duration_since(e.created).unwrap_or_default() > MAX_AGE)
                .map(|(id, _)| id.clone())
                .collect();
            for id in &expired {
                entries.remove(id);
            }
            let mut due = Vec::new();
            for (id, entry) in &mut entries.map {
                let is_due = resend_after.is_none_or(|after| {
                    now.duration_since(entry.last_sent).unwrap_or_default() >= after
                });
                if is_due {
                    entry.last_sent = now;
                    due.push(id.clone());
                }
            }
            (expired, due)
        };
        if !expired.is_empty() {
            self.expired
                .fetch_add(expired.len() as u64, Ordering::Relaxed);
            warn!(
                "outbox: gave up on {} result(s) un-acked for > {}h",
                expired.len(),
                MAX_AGE.as_secs() / 3600
            );
            let mut log = lock(&self.log);
            log.append_acks(&expired);
            self.maybe_compact(&mut log);
        }
        due
    }

    fn maybe_compact(&self, log: &mut Log) {
        if log.records_since_compact <= COMPACT_RECORDS && log.bytes_since_compact <= COMPACT_BYTES
        {
            return;
        }
        let snapshot: Vec<_> = lock(&self.entries)
            .map
            .iter()
            .map(|(id, e)| (id.clone(), e.created, e.msg.clone()))
            .collect();
        match compact_to_disk(&self.path, &snapshot) {
            Ok(fresh) => *log = fresh,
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
    fs::rename(&tmp, path)?;
    if let Some(Ok(dir)) = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map(File::open)
    {
        let _ = dir.sync_all();
    }
    let file = OpenOptions::new().append(true).create(true).open(path)?;
    Ok(Log {
        file,
        len,
        records_since_compact: 0,
        bytes_since_compact: 0,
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
