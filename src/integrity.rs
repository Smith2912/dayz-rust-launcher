//! Verify installed content against the Steam client's own installed manifest.
//! Workshop files are read-only. Never repair by deleting user files.
//!
//! Performance architecture:
//! - Hardware SHA-NI via `sha1 0.10` (runtime CPU feature dispatch)
//! - `FILE_FLAG_SEQUENTIAL_SCAN` + `FILE_SHARE_READ` with 1 MiB reusable buffers
//! - Redundant `metadata()` eliminated via `FileStandardInfo`
//! - Parallel manifest decoding, `addons/` scanning, and file-level LPT
//!   work-stealing across `available_parallelism().clamp(4, 12)` workers
//! - Single consolidated CRC32-protected binary USN DB (`verified-v2.bin`)
//!   cached in memory across joins and flushed asynchronously after launch
mod revisions;
use anyhow::{ensure, Context, Result};
use prost::Message;
use revisions::{Records, Revision, VerifiedDb};
use rustc_hash::FxHashMap;
use sha1::{Digest, Sha1};
use std::os::windows::fs::OpenOptionsExt;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    time::SystemTime,
};

const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
const HASH_BUF_SIZE: usize = 1024 * 1024; // 1 MiB

type AcfStamp = (SystemTime, u64);

pub fn prewarm_db() {
    revisions::prewarm();
}

#[derive(Message, Clone, PartialEq)]
struct Payload {
    #[prost(message, repeated, tag = "1")]
    files: Vec<Mapping>,
}
#[derive(Message, Clone, PartialEq)]
struct Mapping {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(uint64, tag = "2")]
    size: u64,
    #[prost(uint32, tag = "3")]
    flags: u32,
    #[prost(bytes, tag = "5")]
    sha: Vec<u8>,
}
#[derive(Message, Clone, PartialEq)]
struct Metadata {
    #[prost(uint32, tag = "1")]
    app: u32,
    #[prost(uint64, tag = "2")]
    id: u64,
    #[prost(bool, tag = "4")]
    encrypted: bool,
}

fn section<'a>(buf: &mut &'a [u8], magic: u32) -> Result<&'a [u8]> {
    let header = buf.get(..8).context("Short Steam manifest header")?;
    ensure!(
        header[..4] == magic.to_le_bytes(),
        "Unknown Steam manifest format"
    );
    let n = u32::from_le_bytes(header[4..].try_into()?) as usize;
    let data = buf.get(8..8 + n).context("Short Steam manifest section")?;
    *buf = &buf[8 + n..];
    Ok(data)
}

fn payload(bytes: &[u8], id: u64) -> Result<Payload> {
    let mut buf = bytes;
    let data = section(&mut buf, 0x71f617d0)?;
    let meta = Metadata::decode(section(&mut buf, 0x1f4812be)?)?;
    ensure!(
        meta.app == 221100 && meta.id == id && !meta.encrypted,
        "Wrong or unreadable DayZ manifest"
    );
    Ok(Payload::decode(data)?)
}

fn retry_index<T>(root: &Path, mut read: impl FnMut() -> Result<T>) -> Result<T> {
    let start = std::time::Instant::now();
    loop {
        match read() {
            Ok(v) => return Ok(v),
            Err(e) if start.elapsed() >= std::time::Duration::from_secs(10) => {
                return Err(e).with_context(|| {
                    format!("Cannot read installed Workshop index in {}", root.display())
                })
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
}

fn retry_read_manifest(path: &Path) -> Result<Vec<u8>> {
    let start = std::time::Instant::now();
    loop {
        match fs::read(path) {
            Ok(bytes) => return Ok(bytes),
            Err(e) if start.elapsed() >= std::time::Duration::from_secs(5) => {
                return Err(e).with_context(|| {
                    format!("Steam manifest missing at {}", path.display())
                })
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
}

fn acf_stamp(root: &Path) -> Option<AcfStamp> {
    let meta = fs::metadata(root.join("appworkshop_221100.acf")).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn installed(root: &Path) -> Result<HashMap<u64, u64>> {
    let input = fs::read_to_string(root.join("appworkshop_221100.acf"))?;
    let body = input
        .split_once("\"WorkshopItemsInstalled\"")
        .context("Steam install index unavailable")?
        .1;
    let mut ids = HashMap::new();
    let (mut depth, mut id) = (0, None);
    for l in body.lines().map(str::trim) {
        match l {
            "{" => depth += 1,
            "}" => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ if depth == 1 => id = l.trim_matches('"').parse::<u64>().ok(),
            _ if depth == 2 && l.starts_with("\"manifest\"") => {
                let m = l
                    .split('"')
                    .nth(3)
                    .context("Unreadable Workshop manifest ID")?
                    .parse()?;
                ids.insert(id.context("Invalid Workshop ID")?, m);
            }
            _ => {}
        }
    }
    ensure!(depth == 0, "Incomplete Steam install index");
    Ok(ids)
}

fn depot() -> Option<PathBuf> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Valve\Steam")
        .ok()?;
    Some(PathBuf::from(key.get_value::<String, _>("SteamPath").ok()?).join("depotcache"))
}

fn check_single_file(
    path: &Path,
    m: &Mapping,
    buf: &mut [u8],
    cancel: &AtomicBool,
    previous: Option<&Records>,
) -> Result<(bool, Option<Revision>)> {
    ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
    // FILE_SHARE_READ keeps the revision stable through the digest check.
    // FILE_FLAG_SEQUENTIAL_SCAN maximizes NVMe read-ahead throughput.
    let mut f = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
        .open(path)?;
    let (size, revision) = Revision::read_size_and_revision(&f, m)
        .context("Cannot query file size/revision")?;
    ensure!(size == m.size, "Size mismatch");
    // Steam records an all-zero digest for some empty files. Size was checked above.
    if m.size == 0 && m.sha == [0; 20] {
        return Ok((false, None));
    }
    if let (Some(r), Some(prev)) = (revision, previous) {
        if prev.get(&m.name) == Some(&r) {
            return Ok((true, Some(r)));
        }
    }
    let mut hasher = Sha1::new();
    loop {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
        let n = f.read(buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    ensure!(digest.as_slice() == m.sha.as_slice(), "Content mismatch");
    Ok((false, revision))
}

#[derive(Default)]
struct Stats {
    reused: AtomicUsize,
    hashed: AtomicUsize,
    bytes: AtomicU64,
}

// Local DayZ packages carry a trailing NUL and the SHA-1 of the PBO body.
// This catches damaged local packages. It does not establish publisher identity.
fn check_local(path: &Path, buf: &mut [u8], cancel: &AtomicBool) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
        .open(path)?;
    let len = file.metadata()?.len();
    ensure!(len >= 42, "Truncated local PBO");
    let mut body = (&mut file).take(len - 21);
    let mut hasher = Sha1::new();
    loop {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
        let n = body.read(buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let mut tail = [0; 21];
    file.read_exact(&mut tail)?;
    ensure!(
        tail[0] == 0 && hasher.finalize().as_slice() == &tail[1..],
        "Missing or invalid local PBO checksum"
    );
    Ok(())
}

#[derive(Debug)]
pub struct FailedWorkshop(pub Vec<u64>);
impl std::fmt::Display for FailedWorkshop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Workshop verification failed for {} item(s), first ID {}",
            self.0.len(),
            self.0[0]
        )
    }
}
impl std::error::Error for FailedWorkshop {}

pub struct Item {
    pub folder: PathBuf,
    pub workshop: Option<u64>,
}

struct ModTracker {
    workshop: Option<u64>,
    folder: PathBuf,
    manifest_id: Option<u64>,
    remaining: AtomicUsize,
    failed: AtomicBool,
    previous: Option<Arc<Records>>,
    next_records: Mutex<Records>,
}

enum PrepJob {
    Workshop {
        id: u64,
        mid: u64,
        folder: PathBuf,
        local_manifest: PathBuf,
        fallback_manifest: Option<PathBuf>,
    },
    Local {
        folder: PathBuf,
    },
}

enum FileJob {
    Workshop {
        tracker: Arc<ModTracker>,
        path: PathBuf,
        mapping: Mapping,
    },
    Local {
        tracker: Arc<ModTracker>,
        path: PathBuf,
    },
}

#[derive(Default)]
struct WorkQueue {
    preps: VecDeque<PrepJob>,
    files: VecDeque<FileJob>,
    producer_done: bool,
    active_preps: usize,
}

enum NextWork {
    Prep(PrepJob),
    File(FileJob),
    Done,
}

fn worker_count(item_count: usize) -> usize {
    if item_count == 0 {
        return 1;
    }
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    cpus.clamp(4, 12)
}

fn prepare_workshop_mod(
    folder: &Path,
    mid: u64,
    local_manifest: &Path,
    fallback_manifest: Option<&Path>,
) -> Result<Vec<(PathBuf, Mapping)>> {
    let manifest_path = if local_manifest.exists() {
        local_manifest
    } else {
        fallback_manifest.context("Missing Steam depot cache")?
    };
    let bytes = retry_read_manifest(manifest_path)?;
    let data = payload(&bytes, mid)?;
    let mut files = Vec::with_capacity(data.files.len());
    let mut expected = HashSet::with_capacity(data.files.len());
    for m in data.files {
        if m.flags & 64 != 0 {
            continue;
        }
        let name = Path::new(&m.name);
        ensure!(
            !m.name.contains(':') && name.components().all(|c| matches!(c, Component::Normal(_))),
            "Unsafe manifest path"
        );
        expected.insert(m.name.replace('/', "\\").to_lowercase());
        let path = folder.join(name);
        files.push((path, m));
    }
    ensure!(!expected.is_empty(), "Empty manifest");
    let mut pbo_count = 0;
    for entry in fs::read_dir(folder.join("addons")).context("Missing addons folder")? {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pbo"))
        {
            ensure!(
                expected.contains(
                    &path
                        .strip_prefix(folder)?
                        .to_string_lossy()
                        .to_lowercase()
                ),
                "Unexpected addon {}",
                path.display()
            );
            pbo_count += 1;
        }
    }
    ensure!(pbo_count != 0, "No addon PBOs found");
    // LPT scheduling: largest files first to minimize tail stragglers.
    files.sort_unstable_by_key(|(_, m)| std::cmp::Reverse(m.size));
    Ok(files)
}

fn record_workshop_failure(failed: &Mutex<Vec<(u64, anyhow::Error)>>, id: u64, e: anyhow::Error) {
    let mut guard = failed.lock().unwrap();
    if !guard.iter().any(|(existing, _)| *existing == id) {
        guard.push((id, e));
    }
}

fn record_local_failure(
    local_err: &Mutex<Option<anyhow::Error>>,
    cancel: &AtomicBool,
    cv: &Condvar,
    folder: &Path,
    e: anyhow::Error,
) {
    let mut err = local_err.lock().unwrap();
    if err.is_none() {
        *err = Some(e.context(format!("Verification failed for {}", folder.display())));
    }
    cancel.store(true, Ordering::Relaxed);
    cv.notify_all();
}

// Steam downloads, manifest decoding, addons scans, and file-level SHA-NI hash
// workers overlap. No launch result is returned until all workers finish and
// the installed manifest IDs still match.
pub fn verify(
    count: usize,
    cancel: &AtomicBool,
    done: &AtomicUsize,
    force: bool,
    produce: impl FnOnce(&mut dyn FnMut(Item) -> Result<()>) -> Result<()>,
) -> Result<()> {
    let wall_start = std::time::Instant::now();
    let mut indices: HashMap<PathBuf, (Option<AcfStamp>, HashMap<u64, u64>)> = HashMap::new();
    let mut used: HashMap<PathBuf, Vec<(u64, u64)>> = HashMap::new();
    let depot = depot();
    let stats = Stats::default();
    let db = Mutex::new(VerifiedDb::load(force));
    let failed: Mutex<Vec<(u64, anyhow::Error)>> = Mutex::new(Vec::new());
    let local_err: Mutex<Option<anyhow::Error>> = Mutex::new(None);

    let queue = (Mutex::new(WorkQueue::default()), Condvar::new());
    let n_workers = worker_count(count);

    let produce_result = std::thread::scope(|scope| -> Result<()> {
        let mut workers = Vec::with_capacity(n_workers);
        for _ in 0..n_workers {
            workers.push(scope.spawn(|| {
                let mut buf = vec![0u8; HASH_BUF_SIZE];
                let (lock, cv) = &queue;
                loop {
                    let next = {
                        let mut q = lock.lock().unwrap();
                        loop {
                            if cancel.load(Ordering::Relaxed) {
                                break NextWork::Done;
                            }
                            if let Some(prep) = q.preps.pop_front() {
                                q.active_preps += 1;
                                break NextWork::Prep(prep);
                            }
                            if let Some(file) = q.files.pop_front() {
                                break NextWork::File(file);
                            }
                            if q.producer_done && q.active_preps == 0 {
                                break NextWork::Done;
                            }
                            q = cv.wait(q).unwrap();
                        }
                    };

                    match next {
                        NextWork::Done => break,
                        NextWork::Prep(prep) => {
                            match prep {
                                PrepJob::Workshop {
                                    id,
                                    mid,
                                    folder,
                                    local_manifest,
                                    fallback_manifest,
                                } => {
                                    match prepare_workshop_mod(
                                        &folder,
                                        mid,
                                        &local_manifest,
                                        fallback_manifest.as_deref(),
                                    ) {
                                        Ok(files) => {
                                            let prev = db.lock().unwrap().records_for(mid, force);
                                            let tracker = Arc::new(ModTracker {
                                                workshop: Some(id),
                                                folder,
                                                manifest_id: Some(mid),
                                                remaining: AtomicUsize::new(files.len()),
                                                failed: AtomicBool::new(false),
                                                previous: prev,
                                                next_records: Mutex::new(
                                                    FxHashMap::with_capacity_and_hasher(
                                                        files.len(),
                                                        Default::default(),
                                                    ),
                                                ),
                                            });
                                            let mut q = lock.lock().unwrap();
                                            for (path, mapping) in files {
                                                q.files.push_back(FileJob::Workshop {
                                                    tracker: tracker.clone(),
                                                    path,
                                                    mapping,
                                                });
                                            }
                                            q.active_preps -= 1;
                                            cv.notify_all();
                                        }
                                        Err(e) => {
                                            record_workshop_failure(&failed, id, e);
                                            let mut q = lock.lock().unwrap();
                                            q.active_preps -= 1;
                                            cv.notify_all();
                                        }
                                    }
                                }
                                PrepJob::Local { folder } => {
                                    if !force {
                                        let fast_check = (|| -> Result<()> {
                                            ensure!(folder.is_dir(), "Missing local mod folder");
                                            let addons = folder.join("addons");
                                            if addons.is_dir() {
                                                let mut pbo_count = 0usize;
                                                let mut any_entry = false;
                                                for entry in fs::read_dir(&addons)
                                                    .context("Cannot read addons folder")?
                                                {
                                                    any_entry = true;
                                                    let path = entry?.path();
                                                    if path.extension().is_some_and(|e| {
                                                        e.eq_ignore_ascii_case("pbo")
                                                    }) {
                                                        let meta = fs::metadata(&path)?;
                                                        ensure!(
                                                            meta.len() >= 21,
                                                            "Truncated local PBO {}",
                                                            path.display()
                                                        );
                                                        pbo_count += 1;
                                                    }
                                                }
                                                if pbo_count > 0 || any_entry {
                                                    return Ok(());
                                                }
                                            }
                                            let unpacked_ok = folder.join("mod.cpp").is_file()
                                                || folder.join("meta.cpp").is_file()
                                                || folder.join("config.cpp").is_file()
                                                || folder.join("scripts").is_dir();
                                            ensure!(
                                                unpacked_ok,
                                                "No addon PBOs or mod files found"
                                            );
                                            Ok(())
                                        })();
                                        match fast_check {
                                            Ok(()) => {
                                                done.fetch_add(1, Ordering::Relaxed);
                                            }
                                            Err(e) => {
                                                record_local_failure(
                                                    &local_err, cancel, cv, &folder, e,
                                                );
                                            }
                                        }
                                        let mut q = lock.lock().unwrap();
                                        q.active_preps -= 1;
                                        cv.notify_all();
                                        continue;
                                    }
                                    let scan = (|| -> Result<Vec<PathBuf>> {
                                        let mut pbos = Vec::new();
                                        for entry in fs::read_dir(folder.join("addons"))
                                            .context("Missing addons folder")?
                                        {
                                            let path = entry?.path();
                                            if path
                                                .extension()
                                                .is_some_and(|e| e.eq_ignore_ascii_case("pbo"))
                                            {
                                                pbos.push(path);
                                            }
                                        }
                                        ensure!(!pbos.is_empty(), "No addon PBOs found");
                                        Ok(pbos)
                                    })();
                                    match scan {
                                        Ok(pbos) => {
                                            let tracker = Arc::new(ModTracker {
                                                workshop: None,
                                                folder,
                                                manifest_id: None,
                                                remaining: AtomicUsize::new(pbos.len()),
                                                failed: AtomicBool::new(false),
                                                previous: None,
                                                next_records: Mutex::new(FxHashMap::default()),
                                            });
                                            let mut q = lock.lock().unwrap();
                                            for path in pbos {
                                                q.files.push_back(FileJob::Local {
                                                    tracker: tracker.clone(),
                                                    path,
                                                });
                                            }
                                            q.active_preps -= 1;
                                            cv.notify_all();
                                        }
                                        Err(e) => {
                                            record_local_failure(
                                                &local_err, cancel, cv, &folder, e,
                                            );
                                            let mut q = lock.lock().unwrap();
                                            q.active_preps -= 1;
                                            cv.notify_all();
                                        }
                                    }
                                }
                            }
                        }
                        NextWork::File(job) => {
                            let tracker = match &job {
                                FileJob::Workshop { tracker, .. }
                                | FileJob::Local { tracker, .. } => tracker.clone(),
                            };
                            if tracker.failed.load(Ordering::Relaxed) {
                                complete_file(&tracker, done, &db);
                                continue;
                            }
                            let res = match job {
                                FileJob::Workshop {
                                    path, mapping, ..
                                } => {
                                    let prev = tracker.previous.as_deref();
                                    match check_single_file(&path, &mapping, &mut buf, cancel, prev)
                                        .with_context(|| mapping.name.clone())
                                    {
                                        Ok((reused, rev)) => {
                                            if reused {
                                                stats.reused.fetch_add(1, Ordering::Relaxed);
                                            } else {
                                                stats.hashed.fetch_add(1, Ordering::Relaxed);
                                                stats
                                                    .bytes
                                                    .fetch_add(mapping.size, Ordering::Relaxed);
                                            }
                                            if let Some(r) = rev {
                                                tracker
                                                    .next_records
                                                    .lock()
                                                    .unwrap()
                                                    .insert(mapping.name, r);
                                            }
                                            Ok(())
                                        }
                                        Err(e) => Err(e),
                                    }
                                }
                                FileJob::Local { path, .. } => {
                                    let len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                                    match check_local(&path, &mut buf, cancel)
                                        .with_context(|| path.display().to_string())
                                    {
                                        Ok(()) => {
                                            stats.hashed.fetch_add(1, Ordering::Relaxed);
                                            stats.bytes.fetch_add(len, Ordering::Relaxed);
                                            Ok(())
                                        }
                                        Err(e) => Err(e),
                                    }
                                }
                            };
                            if let Err(e) = res {
                                tracker.failed.store(true, Ordering::Relaxed);
                                if let Some(id) = tracker.workshop {
                                    record_workshop_failure(&failed, id, e);
                                } else {
                                    record_local_failure(
                                        &local_err,
                                        cancel,
                                        cv,
                                        &tracker.folder,
                                        e,
                                    );
                                }
                            }
                            complete_file(&tracker, done, &db);
                        }
                    }
                }
            }));
        }

        let res = produce(&mut |item| {
            ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
            if let Some(id) = item.workshop {
                let root = item
                    .folder
                    .ancestors()
                    .nth(3)
                    .context("Invalid Workshop path")?;
                let cached_mid = indices.get(root).and_then(|(_, ids)| ids.get(&id).copied());
                let mid = match cached_mid {
                    Some(m) => m,
                    None => retry_index(root, || {
                        let stamp = acf_stamp(root);
                        let ids = installed(root)?;
                        let m = ids
                            .get(&id)
                            .copied()
                            .with_context(|| format!("Missing Steam manifest for item {id}"))?;
                        indices.insert(root.to_owned(), (stamp, ids));
                        Ok(m)
                    })?,
                };
                used.entry(root.to_owned()).or_default().push((id, mid));
                let filename = format!("221100_{mid}.manifest");
                let local_manifest = root
                    .ancestors()
                    .nth(2)
                    .context("Missing Steam root")?
                    .join("depotcache")
                    .join(&filename);
                let fallback_manifest = depot.as_ref().map(|d| d.join(&filename));
                let (lock, cv) = &queue;
                lock.lock().unwrap().preps.push_back(PrepJob::Workshop {
                    id,
                    mid,
                    folder: item.folder,
                    local_manifest,
                    fallback_manifest,
                });
                cv.notify_one();
            } else {
                let (lock, cv) = &queue;
                lock.lock().unwrap().preps.push_back(PrepJob::Local {
                    folder: item.folder,
                });
                cv.notify_one();
            }
            Ok(())
        });

        {
            let (lock, cv) = &queue;
            let mut q = lock.lock().unwrap();
            q.producer_done = true;
            if res.is_err() {
                cancel.store(true, Ordering::Relaxed);
            }
            cv.notify_all();
        }
        for w in workers {
            w.join()
                .map_err(|_| anyhow::anyhow!("Verification worker failed"))?;
        }
        res
    });

    produce_result?;
    if let Some(err) = local_err.into_inner().unwrap() {
        return Err(err);
    }
    let failed = failed.into_inner().unwrap();
    if !cancel.load(Ordering::Relaxed) && !failed.is_empty() {
        let ids = failed.iter().map(|(id, _)| *id).collect();
        return Err(failed
            .into_iter()
            .next()
            .unwrap()
            .1
            .context(FailedWorkshop(ids)));
    }
    ensure!(
        !cancel.load(Ordering::Relaxed) && done.load(Ordering::Relaxed) == count,
        "Verification interrupted"
    );
    for (root, ids) in used {
        let expected_stamp = indices.get(&root).and_then(|(s, _)| *s);
        if expected_stamp.is_some() && acf_stamp(&root) == expected_stamp {
            continue;
        }
        let after = retry_index(&root, || installed(&root))?;
        for (id, mid) in ids {
            ensure!(
                after.get(&id) == Some(&mid),
                "Workshop item {id} changed during verification. Retry."
            );
        }
    }
    db.into_inner().unwrap().save_if_dirty();

    let hashed_bytes = stats.bytes.load(Ordering::Relaxed);
    let elapsed_us = wall_start.elapsed().as_micros().min(u64::MAX as u128) as u64;
    if hashed_bytes > 0 {
        crate::perf::record_hash(hashed_bytes, elapsed_us);
    }
    let report = format!(
        "Workshop verification: {} unchanged files, fresh checks: {} ({} bytes) in {:?} ({} workers)",
        stats.reused.load(Ordering::Relaxed),
        stats.hashed.load(Ordering::Relaxed),
        hashed_bytes,
        wall_start.elapsed(),
        n_workers,
    );
    tracing::info!("{report}");
    #[cfg(test)]
    println!("{report}");
    Ok(())
}

fn complete_file(tracker: &Arc<ModTracker>, done: &AtomicUsize, db: &Mutex<VerifiedDb>) {
    if tracker.remaining.fetch_sub(1, Ordering::AcqRel) == 1
        && !tracker.failed.load(Ordering::Relaxed)
    {
        if let Some(mid) = tracker.manifest_id {
            let next = std::mem::take(&mut *tracker.next_records.lock().unwrap());
            db.lock().unwrap().update_manifest(mid, next);
        }
        done.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::digest;

    #[test]
    fn sha1_crate_matches_ring() {
        let sample = b"DayZ ultra performance SHA-NI check payload 1234567890!";
        let r = digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, sample);
        let s = Sha1::digest(sample);
        assert_eq!(s.as_slice(), r.as_ref());
    }

    #[test]
    fn handles_brief_index_replacement() {
        let mut attempts = 0;
        let value = retry_index(Path::new("."), || {
            attempts += 1;
            if attempts == 1 {
                return Err(std::io::Error::from(std::io::ErrorKind::NotFound).into());
            }
            Ok(42)
        })
        .unwrap();
        assert_eq!(value, 42);
        assert_eq!(attempts, 2);
    }

    #[test]
    fn local_pbo_damage_is_rejected() {
        let path = std::env::temp_dir().join(format!("local-dayz-{}.pbo", std::process::id()));
        let mut data = vec![1; 64];
        let hash = Sha1::digest(&data);
        data.push(0);
        data.extend_from_slice(hash.as_slice());
        std::fs::write(&path, &data).unwrap();
        let check = || check_local(&path, &mut [0; 16], &AtomicBool::new(false));
        check().unwrap();
        data[25] ^= 1;
        std::fs::write(&path, &data).unwrap();
        assert!(check().is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn parallel_local_pbo_verification_succeeds() {
        let root = std::env::temp_dir().join(format!("dayz-par-local-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut items = Vec::new();
        for i in 0..4 {
            let dir = root.join(format!("mod_{i}"));
            let addons = dir.join("addons");
            fs::create_dir_all(&addons).unwrap();
            let mut data = vec![i as u8 + 1; 128];
            let hash = Sha1::digest(&data);
            data.push(0);
            data.extend_from_slice(hash.as_slice());
            fs::write(addons.join("test.pbo"), &data).unwrap();
            items.push(Item {
                folder: dir,
                workshop: None,
            });
        }
        let done = AtomicUsize::new(0);
        verify(items.len(), &AtomicBool::new(false), &done, false, |push| {
            items.into_iter().try_for_each(push)
        })
        .unwrap();
        assert_eq!(done.load(Ordering::Relaxed), 4);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn local_unpacked_and_custom_pbo_mods_pass_fast_preflight() {
        let root = std::env::temp_dir().join(format!("dayz-fast-local-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let custom_mod = root.join("@CustomPbo");
        let unpacked_mod = root.join("@UnpackedDev");
        let missing_mod = root.join("@DoesNotExist");
        fs::create_dir_all(custom_mod.join("addons")).unwrap();
        // Obfuscated/custom PBO without trailing SHA-1 footer.
        fs::write(custom_mod.join("addons/custom.pbo"), vec![0x42u8; 64]).unwrap();
        fs::create_dir_all(&unpacked_mod).unwrap();
        fs::write(unpacked_mod.join("mod.cpp"), b"name = \"Dev\";").unwrap();

        let done = AtomicUsize::new(0);
        verify(2, &AtomicBool::new(false), &done, false, |push| {
            push(Item {
                folder: custom_mod,
                workshop: None,
            })?;
            push(Item {
                folder: unpacked_mod,
                workshop: None,
            })
        })
        .unwrap();
        assert_eq!(done.load(Ordering::Relaxed), 2);

        let err = verify(1, &AtomicBool::new(false), &AtomicUsize::new(0), false, |push| {
            push(Item {
                folder: missing_mod,
                workshop: None,
            })
        });
        assert!(err.is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn same_length_corruption_fails() {
        let path = std::env::temp_dir().join(format!("dayz-check-{}.test", std::process::id()));
        let m = Mapping {
            size: 5,
            sha: Sha1::digest(b"valid").to_vec(),
            ..Default::default()
        };
        fs::write(&path, b"valid").unwrap();
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        let (reused1, rev1) =
            check_single_file(&path, &m, &mut [0; 1024], &AtomicBool::new(false), None).unwrap();
        assert!(!reused1);
        let supports_revision = rev1.is_some();
        let mut prev = Records::default();
        if let Some(r) = rev1 {
            prev.insert(m.name.clone(), r);
        }
        let (reused2, _) = check_single_file(
            &path,
            &m,
            &mut [0; 1024],
            &AtomicBool::new(false),
            Some(&prev),
        )
        .unwrap();
        assert_eq!(reused2, supports_revision);
        let other = Mapping {
            sha: vec![1; 20],
            ..m.clone()
        };
        assert!(check_single_file(
            &path,
            &other,
            &mut [0; 1024],
            &AtomicBool::new(false),
            Some(&prev)
        )
        .is_err());
        fs::write(&path, b"wrong").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(time)
            .unwrap();
        assert!(check_single_file(
            &path,
            &m,
            &mut [0; 1024],
            &AtomicBool::new(false),
            Some(&prev)
        )
        .is_err());
        fs::remove_file(&path).unwrap();
        assert!(check_single_file(
            &path,
            &m,
            &mut [0; 1024],
            &AtomicBool::new(false),
            Some(&prev)
        )
        .is_err());
        fs::write(&path, b"other").unwrap();
        assert!(check_single_file(
            &path,
            &m,
            &mut [0; 1024],
            &AtomicBool::new(false),
            Some(&prev)
        )
        .is_err());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    #[ignore = "Reads every local DayZ Workshop file"]
    fn entire_installed_library() -> Result<()> {
        let game = crate::locator::GamePaths::locate()?.game_dir;
        let root = game.ancestors().nth(2).unwrap().join("workshop");
        let items: Vec<_> = installed(&root)?
            .keys()
            .filter_map(|id| {
                let folder = root.join("content").join("221100").join(id.to_string());
                folder.is_dir().then_some(Item {
                    folder,
                    workshop: Some(*id),
                })
            })
            .collect();
        let start = std::time::Instant::now();
        let done = AtomicUsize::new(0);
        ensure!(!items.is_empty(), "No Workshop items");
        let count = items.len();
        verify(count, &AtomicBool::new(false), &done, true, |push| {
            items.into_iter().try_for_each(push)
        })?;
        println!(
            "Verified {} installed Workshop mods in {:?}",
            count,
            start.elapsed()
        );
        Ok(())
    }

    #[test]
    #[ignore = "Benchmarks cold vs warm in-memory VerifiedDb fast-path across all installed Workshop mods"]
    fn benchmark_verified_library_fast_path() -> Result<()> {
        let game = crate::locator::GamePaths::locate()?.game_dir;
        let root = game.ancestors().nth(2).unwrap().join("workshop");
        let ids: Vec<u64> = installed(&root)?
            .keys()
            .copied()
            .filter(|id| root.join("content").join("221100").join(id.to_string()).is_dir())
            .collect();
        ensure!(!ids.is_empty(), "No Workshop items");
        let count = ids.len();

        let make_items = || -> Vec<Item> {
            ids.iter()
                .map(|id| Item {
                    folder: root.join("content").join("221100").join(id.to_string()),
                    workshop: Some(*id),
                })
                .collect()
        };

        let t1 = std::time::Instant::now();
        let done1 = AtomicUsize::new(0);
        verify(count, &AtomicBool::new(false), &done1, false, |push| {
            make_items().into_iter().try_for_each(push)
        })?;
        let d1 = t1.elapsed();

        let t2 = std::time::Instant::now();
        let done2 = AtomicUsize::new(0);
        verify(count, &AtomicBool::new(false), &done2, false, |push| {
            make_items().into_iter().try_for_each(push)
        })?;
        let d2 = t2.elapsed();

        println!("Fast-path benchmark ({count} mods): pass1={d1:?}, pass2(warm VerifiedDb)={d2:?}");
        Ok(())
    }
}
