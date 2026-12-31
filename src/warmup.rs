//! Surgical read-only OS page-cache pre-warmer for DayZ engine binaries,
//! vanilla/DLC base packs, and Workshop mod boot sets.
//!
//! Out of tens of gigabytes of PBO archives, DayZ only reads headers,
//! `config.bin`/`config.cpp`/`texHeaders.bin`, `.c`/`.h`/`.hpp` scripts,
//! animation graphs/sets (`.asi`/`.agr`/`.asy`), `.bisign` signatures, and
//! trailing SHA-1 footers during startup-to-handshake (skipping multi-GB
//! textures, models, and lazily-streamed `.anm` clips). Reading those exact
//! ranges in parallel with default cached I/O (`share_mode(7)`, no
//! `FILE_FLAG_SEQUENTIAL_SCAN`) warms the Windows Standby File Cache without
//! modifying game files or creating RAM pressure.
//!
//! Parsed PBO boot-range plans are persisted in `pbo-ranges-v1.bin` (CRC32
//! protected, invalidated on `(mtime_ns, len)` mismatch) so repeat launches
//! skip header parsing completely.
use crate::bincache;
use rustc_hash::FxHashMap;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::Read,
    os::windows::fs::{FileExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

const FILE_SHARE_ALL: u32 = 1 | 2 | 4; // READ | WRITE | DELETE
const SMALL_PBO_BYTES: u64 = 2 * 1024 * 1024;
const MAX_BINARY_BYTES: u64 = 64 * 1024 * 1024;
const INITIAL_HEADER_BYTES: usize = 128 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024 * 1024;
const MAX_BOOT_ENTRY_BYTES: u64 = 4 * 1024 * 1024;
const TAIL_BYTES: u64 = 64 * 1024;
const MERGE_GAP_BYTES: u64 = 64 * 1024;
const MAX_SPAN_BYTES: u64 = 4 * 1024 * 1024;
const CHUNK_BYTES: usize = 256 * 1024;
const SREV_MAGIC: u32 = 0x5665_7273; // b"sreV" LE
const RECENT_TTL: Duration = Duration::from_secs(120);
const MIN_FREE_RAM_BYTES: u64 = 1024 * 1024 * 1024;
const MIN_BUDGET_BYTES: u64 = 64 * 1024 * 1024;
const MAX_BUDGET_BYTES: u64 = 512 * 1024 * 1024;
const FALLBACK_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

const RANGE_CACHE_MAGIC: &[u8; 8] = b"DZPBO001";
const RANGE_CACHE_VERSION: u32 = 1;
const RANGE_CACHE_MAX_BYTES: u64 = 32 * 1024 * 1024;

#[repr(C)]
struct MemoryStatusEx {
    dw_length: u32,
    dw_memory_load: u32,
    ull_total_phys: u64,
    ull_avail_phys: u64,
    ull_total_page_file: u64,
    ull_avail_page_file: u64,
    ull_total_virtual: u64,
    ull_avail_virtual: u64,
    ull_avail_extended_virtual: u64,
}

#[link(name = "kernel32")]
extern "system" {
    fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
}

fn available_physical_bytes() -> Option<u64> {
    let mut status = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0 && status.ull_avail_phys > 0).then_some(status.ull_avail_phys)
}

pub fn compute_budget_bytes(avail_phys: Option<u64>) -> u64 {
    match avail_phys {
        Some(avail) if avail < MIN_FREE_RAM_BYTES => 0,
        Some(avail) => (avail / 10).clamp(MIN_BUDGET_BYTES, MAX_BUDGET_BYTES),
        None => FALLBACK_BUDGET_BYTES,
    }
}

pub fn base_game_binaries(game_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for exe in ["DayZ_BE.exe", "DayZ_x64.exe"] {
        let p = game_dir.join(exe);
        if fs::metadata(&p).is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= MAX_BINARY_BYTES)
        {
            files.push(p);
        }
    }
    if let Ok(rd) = fs::read_dir(game_dir) {
        let mut dlls = Vec::new();
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
                && entry
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= MAX_BINARY_BYTES)
            {
                dlls.push(p);
            }
        }
        dlls.sort_unstable();
        files.extend(dlls);
    }
    files
}

pub fn base_game_pbo_dirs(game_dir: &Path) -> Vec<PathBuf> {
    ["dta", "addons", r"bliss\addons", r"sakhal\addons"]
        .into_iter()
        .map(|rel| game_dir.join(rel))
        .filter(|d| d.is_dir())
        .collect()
}

// ---------------------------------------------------------------------------
// Persistent CRC32 binary PBO boot-range cache (`pbo-ranges-v1.bin`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct CachedPboPlan {
    mtime_ns: i64,
    len: u64,
    ranges: Vec<(u64, u64)>,
}

#[derive(Default)]
struct RangeCacheState {
    loaded: bool,
    dirty: bool,
    entries: FxHashMap<String, CachedPboPlan>,
}

static RANGE_CACHE: OnceLock<Mutex<RangeCacheState>> = OnceLock::new();
static RANGE_SAVE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static RANGE_SAVE_GEN: AtomicU64 = AtomicU64::new(0);

fn range_cache() -> &'static Mutex<RangeCacheState> {
    RANGE_CACHE.get_or_init(|| Mutex::new(RangeCacheState::default()))
}

fn range_save_lock() -> &'static Mutex<()> {
    RANGE_SAVE_LOCK.get_or_init(|| Mutex::new(()))
}

fn file_mtime_ns(meta: &fs::Metadata) -> Option<i64> {
    let dur = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(dur.as_nanos()).ok()
}

fn cache_key(path: &Path) -> String {
    path.to_string_lossy().to_ascii_lowercase()
}

fn ensure_range_cache_loaded() {
    {
        let guard = range_cache().lock().unwrap();
        if guard.loaded {
            return;
        }
    }
    let loaded = crate::gui::session::path("pbo-ranges-v1.bin")
        .and_then(|p| bincache::load(&p, RANGE_CACHE_MAGIC, RANGE_CACHE_VERSION, RANGE_CACHE_MAX_BYTES))
        .and_then(|b| decode_range_cache(&b))
        .unwrap_or_default();
    let mut guard = range_cache().lock().unwrap();
    if !guard.loaded {
        for (k, v) in loaded {
            guard.entries.entry(k).or_insert(v);
        }
        guard.loaded = true;
    }
}

fn lookup_cached_plan(key: &str, mtime_ns: i64, len: u64) -> Option<Vec<(u64, u64)>> {
    let guard = range_cache().lock().unwrap();
    let plan = guard.entries.get(key)?;
    (plan.mtime_ns == mtime_ns && plan.len == len).then(|| plan.ranges.clone())
}

fn store_cached_plan(key: String, mtime_ns: i64, len: u64, ranges: Vec<(u64, u64)>) {
    let mut guard = range_cache().lock().unwrap();
    guard.loaded = true;
    let next = CachedPboPlan {
        mtime_ns,
        len,
        ranges,
    };
    if guard.entries.get(&key) != Some(&next) {
        guard.entries.insert(key, next);
        guard.dirty = true;
    }
}

fn flush_range_cache_if_dirty() {
    let Some(path) = crate::gui::session::path("pbo-ranges-v1.bin") else {
        return;
    };
    let snapshot = {
        let mut guard = range_cache().lock().unwrap();
        if !guard.dirty {
            return;
        }
        guard.dirty = false;
        guard.entries.clone()
    };
    let gen = RANGE_SAVE_GEN.fetch_add(1, Ordering::Release) + 1;
    let _ = std::thread::Builder::new()
        .name("pbo-range-save".into())
        .spawn(move || {
            let _io = range_save_lock().lock().unwrap();
            if RANGE_SAVE_GEN.load(Ordering::Acquire) != gen {
                return;
            }
            let payload = encode_range_cache(&snapshot);
            if let Err(e) = bincache::save(&path, RANGE_CACHE_MAGIC, RANGE_CACHE_VERSION, &payload) {
                tracing::warn!("Could not persist pbo-ranges-v1.bin: {e}");
            }
        });
}

fn encode_range_cache(entries: &FxHashMap<String, CachedPboPlan>) -> Vec<u8> {
    let mut w = bincache::Writer::with_capacity(entries.len() * 96 + 16);
    w.u32(entries.len() as u32);
    for (key, plan) in entries {
        w.str(key);
        w.i64(plan.mtime_ns);
        w.u64(plan.len);
        w.u32(plan.ranges.len() as u32);
        for &(s, e) in &plan.ranges {
            w.u64(s);
            w.u64(e);
        }
    }
    w.into_bytes()
}

fn decode_range_cache(bytes: &[u8]) -> Option<FxHashMap<String, CachedPboPlan>> {
    let mut r = bincache::Reader::new(bytes);
    let count = r.u32()? as usize;
    if count > 200_000 {
        return None;
    }
    let mut map = FxHashMap::with_capacity_and_hasher(count, Default::default());
    for _ in 0..count {
        let key = r.str()?;
        let mtime_ns = r.i64()?;
        let len = r.u64()?;
        let rcount = r.u32()? as usize;
        if rcount > 65_536 {
            return None;
        }
        let mut ranges = Vec::with_capacity(rcount);
        for _ in 0..rcount {
            let s = r.u64()?;
            let e = r.u64()?;
            if s < e && e <= len {
                ranges.push((s, e));
            }
        }
        map.insert(
            key,
            CachedPboPlan {
                mtime_ns,
                len,
                ranges,
            },
        );
    }
    Some(map)
}

// ---------------------------------------------------------------------------
// Controller & stats
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WarmupStats {
    pub binaries: usize,
    pub folders: usize,
    pub pbos: usize,
    pub bisigns: usize,
    pub cache_hits: usize,
    pub bytes: u64,
    pub elapsed: Duration,
    pub cancelled: bool,
    pub budget_hit: bool,
}

#[derive(Clone, Default)]
pub struct WarmupController {
    active_cancels: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
    recent: Arc<Mutex<HashMap<PathBuf, Instant>>>,
    in_flight: Arc<Mutex<HashSet<PathBuf>>>,
}

impl WarmupController {
    pub fn cancel(&self) {
        let flags = {
            let mut active = self.active_cancels.lock().unwrap();
            std::mem::take(&mut *active)
        };
        for flag in flags {
            flag.store(true, Ordering::Relaxed);
        }
        self.in_flight.lock().unwrap().clear();
    }

    pub fn prewarm_base_game_async(&self, game_dir: PathBuf) {
        self.spawn_batch("pbo-warmup-base", game_dir, true, Vec::new());
    }

    pub fn prewarm_async(&self, game_dir: PathBuf, mod_folders: Vec<PathBuf>) {
        self.spawn_batch("pbo-warmup", game_dir, true, mod_folders);
    }

    /// Offloads `ISteamUGC::item_install_info` + `addons/` checks completely off
    /// the UI thread before reserving and warming uncached folders.
    pub fn prewarm_workshop_async(
        &self,
        game_dir: PathBuf,
        client: steamworks::Client,
        ids: Vec<u64>,
    ) {
        if ids.is_empty() {
            return;
        }
        let ctrl = self.clone();
        let _ = std::thread::Builder::new()
            .name("pbo-warmup-resolve".into())
            .spawn(move || {
                crate::winproc::set_below_normal_priority();
                let ugc = client.ugc();
                let folders: Vec<PathBuf> = ids
                    .into_iter()
                    .filter_map(|id| {
                        let info = ugc.item_install_info(steamworks::PublishedFileId(id))?;
                        let p = PathBuf::from(info.folder);
                        (info.timestamp != 0 && p.join("addons").is_dir()).then_some(p)
                    })
                    .collect();
                ctrl.spawn_batch("pbo-warmup", game_dir, true, folders);
            });
    }

    fn reserve_batch(
        &self,
        game_dir: &Path,
        include_base: bool,
        mod_folders: Vec<PathBuf>,
    ) -> (Vec<PathBuf>, Option<PathBuf>, Vec<PathBuf>, Vec<PathBuf>) {
        let now = Instant::now();
        let mut recent = self.recent.lock().unwrap();
        recent.retain(|_, t| now.duration_since(*t) < RECENT_TTL);
        let mut in_flight = self.in_flight.lock().unwrap();
        let mut seen = HashSet::new();
        let mut whole_files = Vec::new();
        let mut bin_key = None;
        let mut pbo_dirs = Vec::new();
        let mut reserved = Vec::new();

        if include_base {
            let sentinel = game_dir.join("__base_bins__");
            if !recent.contains_key(&sentinel) && !in_flight.contains(&sentinel) {
                let bins = base_game_binaries(game_dir);
                if !bins.is_empty() {
                    in_flight.insert(sentinel.clone());
                    reserved.push(sentinel.clone());
                    bin_key = Some(sentinel);
                    whole_files = bins;
                }
            }
            for dir in base_game_pbo_dirs(game_dir) {
                if !recent.contains_key(&dir) && !in_flight.contains(&dir) && seen.insert(dir.clone())
                {
                    in_flight.insert(dir.clone());
                    reserved.push(dir.clone());
                    pbo_dirs.push(dir);
                }
            }
        }

        for folder in mod_folders {
            let addons = folder.join("addons");
            if !recent.contains_key(&addons)
                && !in_flight.contains(&addons)
                && seen.insert(addons.clone())
            {
                in_flight.insert(addons.clone());
                reserved.push(addons.clone());
                pbo_dirs.push(addons);
            }
        }

        (whole_files, bin_key, pbo_dirs, reserved)
    }

    fn spawn_batch(
        &self,
        thread_name: &str,
        game_dir: PathBuf,
        include_base: bool,
        mod_folders: Vec<PathBuf>,
    ) {
        let (whole_files, bin_key, pbo_dirs, reserved) =
            self.reserve_batch(&game_dir, include_base, mod_folders);
        if reserved.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_fallback = Arc::clone(&cancel);
        let reserved_fallback = reserved.clone();
        self.active_cancels.lock().unwrap().push(cancel.clone());
        let recent_ref = self.recent.clone();
        let in_flight_ref = self.in_flight.clone();
        let cancels_ref = self.active_cancels.clone();
        let spawned = std::thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || {
                struct BatchGuard {
                    reserved: Vec<PathBuf>,
                    in_flight: Arc<Mutex<HashSet<PathBuf>>>,
                    cancels: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
                    cancel: Arc<AtomicBool>,
                }
                impl Drop for BatchGuard {
                    fn drop(&mut self) {
                        {
                            let mut inf = self.in_flight.lock().unwrap();
                            for k in &self.reserved {
                                inf.remove(k);
                            }
                        }
                        let mut active = self.cancels.lock().unwrap();
                        active.retain(|f| !Arc::ptr_eq(f, &self.cancel));
                    }
                }
                let _guard = BatchGuard {
                    reserved,
                    in_flight: in_flight_ref,
                    cancels: cancels_ref,
                    cancel: cancel.clone(),
                };
                crate::winproc::set_below_normal_priority();
                let budget = compute_budget_bytes(available_physical_bytes());
                if budget == 0 {
                    tracing::info!("Fast handshake pre-warm skipped (low free RAM)");
                    return;
                }
                let stats = prewarm_targets(
                    &whole_files,
                    &pbo_dirs,
                    budget,
                    &cancel,
                    true,
                    |dir| {
                        recent_ref.lock().unwrap().insert(dir.to_owned(), Instant::now());
                    },
                );
                if !stats.cancelled && !stats.budget_hit {
                    if let Some(bk) = bin_key {
                        recent_ref.lock().unwrap().insert(bk, Instant::now());
                    }
                }
                tracing::info!(
                    "Fast handshake pre-warm: {} bins, {} folders ({} PBOs, {} cached, {} .bisign, {:.1} MB) in {:?}{}",
                    stats.binaries,
                    stats.folders,
                    stats.pbos,
                    stats.cache_hits,
                    stats.bisigns,
                    stats.bytes as f64 / (1024.0 * 1024.0),
                    stats.elapsed,
                    if stats.cancelled {
                        " [cancelled]"
                    } else if stats.budget_hit {
                        " [budget cap]"
                    } else {
                        ""
                    }
                );
            });
        if spawned.is_err() {
            let mut inf = self.in_flight.lock().unwrap();
            let mut active = self.active_cancels.lock().unwrap();
            active.retain(|f| !Arc::ptr_eq(f, &cancel_fallback));
            for key in reserved_fallback {
                inf.remove(&key);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// PBO boot-set scanner & parallel cached reader
// ---------------------------------------------------------------------------

fn is_boot_entry(name: &[u8]) -> bool {
    let base = match name.iter().rposition(|&b| b == b'\\' || b == b'/') {
        Some(i) => &name[i + 1..],
        None => name,
    };
    if base.is_empty() {
        return false;
    }
    if base.eq_ignore_ascii_case(b"config.bin")
        || base.eq_ignore_ascii_case(b"config.cpp")
        || base.eq_ignore_ascii_case(b"texheaders.bin")
        || base.eq_ignore_ascii_case(b"$pboprefix$")
    {
        return true;
    }
    let Some(dot) = base.iter().rposition(|&b| b == b'.') else {
        return false;
    };
    let ext = &base[dot + 1..];
    ext.eq_ignore_ascii_case(b"c")
        || ext.eq_ignore_ascii_case(b"h")
        || ext.eq_ignore_ascii_case(b"hpp")
        || ext.eq_ignore_ascii_case(b"asi")
        || ext.eq_ignore_ascii_case(b"agr")
        || ext.eq_ignore_ascii_case(b"asy")
        || ext.eq_ignore_ascii_case(b"cfg")
        || ext.eq_ignore_ascii_case(b"layout")
        || ext.eq_ignore_ascii_case(b"imageset")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ParsedHeader {
    data_start: Option<u64>,
    complete: bool,
}

fn parse_pbo_header(buf: &[u8], boot_entries: &mut Vec<(u64, u64)>) -> ParsedHeader {
    boot_entries.clear();
    let mut pos = 0usize;
    let mut rel_offset = 0u64;
    while pos < buf.len() {
        let Some(nul_rel) = memchr::memchr(0, &buf[pos..]) else {
            return ParsedHeader {
                data_start: None,
                complete: false,
            };
        };
        let name = &buf[pos..pos + nul_rel];
        let meta_start = pos + nul_rel + 1;
        if meta_start + 20 > buf.len() {
            return ParsedHeader {
                data_start: None,
                complete: false,
            };
        }
        let packing = u32::from_le_bytes([
            buf[meta_start],
            buf[meta_start + 1],
            buf[meta_start + 2],
            buf[meta_start + 3],
        ]);
        let data_size = u32::from_le_bytes([
            buf[meta_start + 16],
            buf[meta_start + 17],
            buf[meta_start + 18],
            buf[meta_start + 19],
        ]);
        pos = meta_start + 20;
        if name.is_empty() && packing == SREV_MAGIC {
            loop {
                let Some(k_rel) = memchr::memchr(0, &buf[pos..]) else {
                    return ParsedHeader {
                        data_start: None,
                        complete: false,
                    };
                };
                if k_rel == 0 {
                    pos += 1;
                    break;
                }
                let val_start = pos + k_rel + 1;
                let Some(v_rel) = memchr::memchr(0, &buf[val_start..]) else {
                    return ParsedHeader {
                        data_start: None,
                        complete: false,
                    };
                };
                pos = val_start + v_rel + 1;
            }
            continue;
        }
        if name.is_empty() && packing == 0 && data_size == 0 {
            return ParsedHeader {
                data_start: Some(pos as u64),
                complete: true,
            };
        }
        let sz = u64::from(data_size);
        if sz > 0 && is_boot_entry(name) {
            boot_entries.push((rel_offset, sz.min(MAX_BOOT_ENTRY_BYTES)));
        }
        rel_offset = rel_offset.saturating_add(sz);
    }
    ParsedHeader {
        data_start: None,
        complete: false,
    }
}

fn coalesce_ranges(mut ranges: Vec<(u64, u64)>, merge_gap: u64, max_span: u64) -> Vec<(u64, u64)> {
    ranges.retain(|&(s, e)| s < e);
    if ranges.len() <= 1 {
        return ranges;
    }
    ranges.sort_unstable_by_key(|&(s, _)| s);
    let mut out = Vec::with_capacity(ranges.len());
    let (mut cur_s, mut cur_e) = ranges[0];
    for (s, e) in ranges.into_iter().skip(1) {
        if s <= cur_e.saturating_add(merge_gap) && e.max(cur_e) - cur_s <= max_span {
            cur_e = cur_e.max(e);
        } else {
            out.push((cur_s, cur_e));
            cur_s = s;
            cur_e = e;
        }
    }
    out.push((cur_s, cur_e));
    out
}

fn plan_pbo_ranges(
    file_len: u64,
    header_bytes_read: u64,
    data_start: Option<u64>,
    boot_entries: &[(u64, u64)],
) -> Vec<(u64, u64)> {
    let mut ranges = Vec::with_capacity(boot_entries.len() + 1);
    if let Some(base) = data_start {
        for &(rel, sz) in boot_entries {
            let start = base.saturating_add(rel).max(header_bytes_read);
            let end = base.saturating_add(rel).saturating_add(sz).min(file_len);
            if start < end {
                ranges.push((start, end));
            }
        }
    }
    let tail_start = file_len.saturating_sub(TAIL_BYTES).max(header_bytes_read);
    if tail_start < file_len {
        ranges.push((tail_start, file_len));
    }
    coalesce_ranges(ranges, MERGE_GAP_BYTES, MAX_SPAN_BYTES)
}

fn claim_budget(remaining: &AtomicU64, want: u64, budget_hit: &AtomicBool) -> u64 {
    let mut cur = remaining.load(Ordering::Relaxed);
    loop {
        if cur == 0 {
            budget_hit.store(true, Ordering::Relaxed);
            return 0;
        }
        let take = cur.min(want);
        match remaining.compare_exchange_weak(cur, cur - take, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => {
                if take < want {
                    budget_hit.store(true, Ordering::Relaxed);
                }
                return take;
            }
            Err(next) => cur = next,
        }
    }
}

fn open_cached_readonly(path: &Path) -> std::io::Result<fs::File> {
    // Default cached I/O (flags = 0) retains read pages in Windows Standby Cache.
    // share_mode(7) permits concurrent Steam, DayZ, BattlEye, and AV access.
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_ALL)
        .custom_flags(0)
        .open(path)
}

fn warm_whole_file(
    path: &Path,
    scratch: &mut [u8],
    cancel: &AtomicBool,
    remaining: &AtomicU64,
    budget_hit: &AtomicBool,
) -> u64 {
    if cancel.load(Ordering::Relaxed) {
        return 0;
    }
    let Ok(mut file) = open_cached_readonly(path) else {
        return 0;
    };
    let mut read_total = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let grant = claim_budget(remaining, scratch.len() as u64, budget_hit);
        if grant == 0 {
            break;
        }
        let limit = grant as usize;
        match file.read(&mut scratch[..limit]) {
            Ok(0) => {
                remaining.fetch_add(grant, Ordering::Relaxed);
                break;
            }
            Ok(n) => {
                read_total += n as u64;
                if (n as u64) < grant {
                    remaining.fetch_add(grant - n as u64, Ordering::Relaxed);
                }
            }
            Err(_) => {
                remaining.fetch_add(grant, Ordering::Relaxed);
                break;
            }
        }
    }
    read_total
}

fn read_range(
    file: &fs::File,
    start: u64,
    end: u64,
    scratch: &mut [u8],
    cancel: &AtomicBool,
    remaining: &AtomicU64,
    budget_hit: &AtomicBool,
) -> u64 {
    let mut offset = start;
    let mut total = 0u64;
    while offset < end {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let want = (end - offset).min(scratch.len() as u64);
        let grant = claim_budget(remaining, want, budget_hit);
        if grant == 0 {
            break;
        }
        let limit = grant as usize;
        match file.seek_read(&mut scratch[..limit], offset) {
            Ok(0) => {
                remaining.fetch_add(grant, Ordering::Relaxed);
                break;
            }
            Ok(n) => {
                offset += n as u64;
                total += n as u64;
                if (n as u64) < grant {
                    remaining.fetch_add(grant - n as u64, Ordering::Relaxed);
                }
            }
            Err(_) => {
                remaining.fetch_add(grant, Ordering::Relaxed);
                break;
            }
        }
    }
    total
}

#[allow(clippy::too_many_arguments)]
fn warm_pbo(
    path: &Path,
    scratch: &mut [u8],
    hdr_buf: &mut Vec<u8>,
    entries: &mut Vec<(u64, u64)>,
    use_range_cache: bool,
    cancel: &AtomicBool,
    remaining: &AtomicU64,
    budget_hit: &AtomicBool,
) -> (u64, bool) {
    if cancel.load(Ordering::Relaxed) {
        return (0, false);
    }
    let Ok(file) = open_cached_readonly(path) else {
        return (0, false);
    };
    let Ok(meta) = file.metadata() else {
        return (0, false);
    };
    let file_len = meta.len();
    if file_len == 0 {
        return (0, false);
    }
    if file_len <= SMALL_PBO_BYTES {
        let n = read_range(&file, 0, file_len, scratch, cancel, remaining, budget_hit);
        return (n, false);
    }

    let mtime_opt = use_range_cache.then(|| file_mtime_ns(&meta)).flatten();
    let key_opt = mtime_opt.map(|_| cache_key(path));
    if let (Some(mtime_ns), Some(key)) = (mtime_opt, key_opt.as_deref()) {
        if let Some(cached_ranges) = lookup_cached_plan(key, mtime_ns, file_len) {
            let mut total = 0u64;
            for (s, e) in cached_ranges {
                if cancel.load(Ordering::Relaxed) || remaining.load(Ordering::Relaxed) == 0 {
                    break;
                }
                total += read_range(&file, s, e, scratch, cancel, remaining, budget_hit);
            }
            return (total, true);
        }
    }

    let max_hdr = file_len.min(MAX_HEADER_BYTES as u64) as usize;
    let mut target = INITIAL_HEADER_BYTES.min(max_hdr);
    hdr_buf.clear();
    let mut total = 0u64;
    let parsed = loop {
        if cancel.load(Ordering::Relaxed) {
            return (total, false);
        }
        let have = hdr_buf.len();
        if have < target {
            let need = (target - have) as u64;
            let grant = claim_budget(remaining, need, budget_hit);
            if grant == 0 {
                return (total, false);
            }
            let read_len = grant as usize;
            hdr_buf.resize(have + read_len, 0);
            let mut filled = 0usize;
            while filled < read_len {
                match file.seek_read(
                    &mut hdr_buf[have + filled..have + read_len],
                    (have + filled) as u64,
                ) {
                    Ok(0) => break,
                    Ok(n) => filled += n,
                    Err(_) => break,
                }
            }
            if filled < read_len {
                hdr_buf.truncate(have + filled);
                remaining.fetch_add((read_len - filled) as u64, Ordering::Relaxed);
            }
            total += filled as u64;
            if filled == 0 {
                break parse_pbo_header(hdr_buf, entries);
            }
        }
        let p = parse_pbo_header(hdr_buf, entries);
        if p.complete || hdr_buf.len() >= max_hdr {
            break p;
        }
        target = (target * 2).min(max_hdr);
    };

    let hdr_len = hdr_buf.len() as u64;
    let after_hdr = plan_pbo_ranges(file_len, hdr_len, parsed.data_start, entries);
    for &(s, e) in &after_hdr {
        if cancel.load(Ordering::Relaxed) || remaining.load(Ordering::Relaxed) == 0 {
            break;
        }
        total += read_range(&file, s, e, scratch, cancel, remaining, budget_hit);
    }

    if let (Some(mtime_ns), Some(key)) = (mtime_opt, key_opt) {
        if hdr_len > 0
            && (parsed.complete || hdr_len >= max_hdr as u64)
            && !cancel.load(Ordering::Relaxed)
        {
            let mut full = Vec::with_capacity(after_hdr.len() + 1);
            full.push((0, hdr_len));
            full.extend(after_hdr);
            let full = coalesce_ranges(full, MERGE_GAP_BYTES, MAX_SPAN_BYTES);
            store_cached_plan(key, mtime_ns, file_len, full);
        }
    }

    (total, false)
}

enum TaskKind {
    WholeFile(PathBuf),
    Pbo(PathBuf),
    Bisign(PathBuf),
}

struct WarmTask {
    kind: TaskKind,
    dir_idx: Option<usize>,
}

pub fn prewarm_targets(
    whole_files: &[PathBuf],
    pbo_dirs: &[PathBuf],
    budget_bytes: u64,
    cancel: &AtomicBool,
    use_range_cache: bool,
    on_dir_done: impl Fn(&Path) + Sync,
) -> WarmupStats {
    let start = Instant::now();
    if budget_bytes == 0 || cancel.load(Ordering::Relaxed) {
        return WarmupStats {
            cancelled: cancel.load(Ordering::Relaxed),
            budget_hit: budget_bytes == 0,
            elapsed: start.elapsed(),
            ..Default::default()
        };
    }

    if use_range_cache {
        ensure_range_cache_loaded();
    }

    let mut tasks = Vec::with_capacity(whole_files.len() + pbo_dirs.len() * 8);
    for file in whole_files {
        tasks.push(WarmTask {
            kind: TaskKind::WholeFile(file.clone()),
            dir_idx: None,
        });
    }

    let mut folders = 0usize;
    let mut dir_remaining = Vec::with_capacity(pbo_dirs.len());
    for (dir_idx, dir) in pbo_dirs.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return WarmupStats {
                folders,
                cancelled: true,
                elapsed: start.elapsed(),
                ..Default::default()
            };
        }
        let Ok(rd) = fs::read_dir(dir) else {
            dir_remaining.push(AtomicUsize::new(0));
            continue;
        };
        folders += 1;
        let before = tasks.len();
        for entry in rd.flatten() {
            let path = entry.path();
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if ext.eq_ignore_ascii_case("pbo") {
                tasks.push(WarmTask {
                    kind: TaskKind::Pbo(path),
                    dir_idx: Some(dir_idx),
                });
            } else if ext.eq_ignore_ascii_case("bisign") {
                tasks.push(WarmTask {
                    kind: TaskKind::Bisign(path),
                    dir_idx: Some(dir_idx),
                });
            }
        }
        let added = tasks.len() - before;
        dir_remaining.push(AtomicUsize::new(added));
        if added == 0 {
            on_dir_done(dir);
        }
    }

    if tasks.is_empty() {
        return WarmupStats {
            folders,
            elapsed: start.elapsed(),
            ..Default::default()
        };
    }

    let next_idx = AtomicUsize::new(0);
    let remaining = AtomicU64::new(budget_bytes);
    let budget_hit = AtomicBool::new(false);
    let binaries = AtomicUsize::new(0);
    let pbos = AtomicUsize::new(0);
    let bisigns = AtomicUsize::new(0);
    let cache_hits = AtomicUsize::new(0);
    let bytes = AtomicU64::new(0);
    let n_workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(4, 8)
        .min(tasks.len());

    std::thread::scope(|scope| {
        for _ in 0..n_workers {
            scope.spawn(|| {
                crate::winproc::set_below_normal_priority();
                let mut scratch = vec![0u8; CHUNK_BYTES];
                let mut hdr_buf = Vec::with_capacity(INITIAL_HEADER_BYTES);
                let mut entries = Vec::with_capacity(256);
                loop {
                    if cancel.load(Ordering::Relaxed) || remaining.load(Ordering::Relaxed) == 0 {
                        if remaining.load(Ordering::Relaxed) == 0 {
                            budget_hit.store(true, Ordering::Relaxed);
                        }
                        break;
                    }
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    let Some(task) = tasks.get(idx) else {
                        break;
                    };
                    match &task.kind {
                        TaskKind::WholeFile(path) => {
                            let n =
                                warm_whole_file(path, &mut scratch, cancel, &remaining, &budget_hit);
                            binaries.fetch_add(1, Ordering::Relaxed);
                            bytes.fetch_add(n, Ordering::Relaxed);
                        }
                        TaskKind::Pbo(path) => {
                            let (n, hit) = warm_pbo(
                                path,
                                &mut scratch,
                                &mut hdr_buf,
                                &mut entries,
                                use_range_cache,
                                cancel,
                                &remaining,
                                &budget_hit,
                            );
                            pbos.fetch_add(1, Ordering::Relaxed);
                            if hit {
                                cache_hits.fetch_add(1, Ordering::Relaxed);
                            }
                            bytes.fetch_add(n, Ordering::Relaxed);
                        }
                        TaskKind::Bisign(path) => {
                            let n =
                                warm_whole_file(path, &mut scratch, cancel, &remaining, &budget_hit);
                            bisigns.fetch_add(1, Ordering::Relaxed);
                            bytes.fetch_add(n, Ordering::Relaxed);
                        }
                    }
                    if let Some(d_idx) = task.dir_idx {
                        if !cancel.load(Ordering::Relaxed)
                            && !budget_hit.load(Ordering::Relaxed)
                            && dir_remaining[d_idx].fetch_sub(1, Ordering::AcqRel) == 1
                        {
                            on_dir_done(&pbo_dirs[d_idx]);
                        }
                    }
                }
            });
        }
    });

    if use_range_cache {
        flush_range_cache_if_dirty();
    }

    WarmupStats {
        binaries: binaries.load(Ordering::Relaxed),
        folders,
        pbos: pbos.load(Ordering::Relaxed),
        bisigns: bisigns.load(Ordering::Relaxed),
        cache_hits: cache_hits.load(Ordering::Relaxed),
        bytes: bytes.load(Ordering::Relaxed),
        elapsed: start.elapsed(),
        cancelled: cancel.load(Ordering::Relaxed),
        budget_hit: budget_hit.load(Ordering::Relaxed),
    }
}

#[cfg(test)]
pub fn prewarm_dirs(dirs: &[PathBuf], budget_bytes: u64, cancel: &AtomicBool) -> WarmupStats {
    prewarm_targets(&[], dirs, budget_bytes, cancel, false, |_| {})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_entry(out: &mut Vec<u8>, name: &str, packing: u32, data_size: u32) {
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        out.extend_from_slice(&packing.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&data_size.to_le_bytes());
    }

    #[test]
    fn pbo_parser_extracts_exact_boot_entry_offsets_and_skips_assets_and_anm() {
        let mut pbo = Vec::new();
        push_entry(&mut pbo, "", SREV_MAGIC, 0);
        pbo.extend_from_slice(b"prefix\0TestMod\0\0");
        push_entry(&mut pbo, "config.bin", 0, 4096);
        push_entry(&mut pbo, "data\\big_texture.paa", 0, 3 * 1024 * 1024);
        push_entry(&mut pbo, "anims\\idle.anm", 0, 2 * 1024 * 1024);
        push_entry(&mut pbo, "scripts\\3_game\\init.c", 0, 2048);
        push_entry(&mut pbo, "anims\\move.asi", 0, 1024);
        push_entry(&mut pbo, "", 0, 0);
        let data_start = pbo.len() as u64;
        let skip_bytes = 3 * 1024 * 1024 + 2 * 1024 * 1024;
        let file_len = data_start + 4096 + skip_bytes + 2048 + 1024 + 21;

        let mut entries = Vec::new();
        let parsed = parse_pbo_header(&pbo, &mut entries);
        assert!(parsed.complete);
        assert_eq!(parsed.data_start, Some(data_start));
        assert_eq!(
            entries,
            vec![
                (0, 4096),
                (4096 + skip_bytes, 2048),
                (4096 + skip_bytes + 2048, 1024),
            ]
        );
        let ranges = plan_pbo_ranges(file_len, 0, parsed.data_start, &entries);
        // config.bin stays separate from the 5 MB .paa + .anm gap; init.c, move.asi, and tail coalesce.
        assert_eq!(ranges.len(), 2);
        assert_eq!(ranges[0], (data_start, data_start + 4096));
        assert_eq!(ranges[1], (file_len - TAIL_BYTES, file_len));
        assert!(ranges[1].0 > data_start + 4096 + 4 * 1024 * 1024);
    }

    #[test]
    fn coalesce_ranges_merges_nearby_and_caps_span() {
        let merged = coalesce_ranges(
            vec![
                (100, 500),
                (500 + 32_000, 40_000),
                (200_000, 3_000_000),
                (3_000_000 + 1000, 4_500_000),
            ],
            MERGE_GAP_BYTES,
            MAX_SPAN_BYTES,
        );
        assert_eq!(
            merged,
            vec![(100, 40_000), (200_000, 3_000_000), (3_001_000, 4_500_000)]
        );
    }

    #[test]
    fn range_cache_binary_round_trip_and_invalidation() {
        let mut map = FxHashMap::default();
        map.insert(
            r"c:\dayz\addons\core.pbo".to_owned(),
            CachedPboPlan {
                mtime_ns: 1_700_000_000_123_456_789,
                len: 10_000_000,
                ranges: vec![(0, 65_536), (5_000_000, 5_065_536)],
            },
        );
        let bytes = encode_range_cache(&map);
        let path = std::env::temp_dir().join(format!("dayz-pbo-ranges-{}.bin", std::process::id()));
        bincache::save(&path, RANGE_CACHE_MAGIC, RANGE_CACHE_VERSION, &bytes).unwrap();
        let raw = bincache::load(&path, RANGE_CACHE_MAGIC, RANGE_CACHE_VERSION, 1 << 20).unwrap();
        let decoded = decode_range_cache(&raw).unwrap();
        assert_eq!(decoded, map);
        let _ = fs::remove_file(&path);

        // Verify lookup invalidates on mtime or len mismatch.
        let key = format!("__test_range_cache_{}__", std::process::id());
        store_cached_plan(key.clone(), 42, 1000, vec![(0, 500)]);
        assert_eq!(lookup_cached_plan(&key, 42, 1000), Some(vec![(0, 500)]));
        assert_eq!(lookup_cached_plan(&key, 43, 1000), None);
        assert_eq!(lookup_cached_plan(&key, 42, 1001), None);
        range_cache().lock().unwrap().entries.remove(&key);
        range_cache().lock().unwrap().dirty = false;
    }

    #[test]
    fn in_flight_dedupe_does_not_cancel_same_folders() {
        let ctrl = WarmupController::default();
        let game = PathBuf::from(r"C:\nonexistent-dayz-game-test");
        let mod_dir = PathBuf::from(r"C:\nonexistent-dayz-mod-test");
        let addons = mod_dir.join("addons");
        let flag = Arc::new(AtomicBool::new(false));
        ctrl.active_cancels.lock().unwrap().push(flag.clone());
        ctrl.in_flight.lock().unwrap().insert(addons.clone());

        let (whole, bk, dirs, reserved) =
            ctrl.reserve_batch(&game, false, vec![mod_dir.clone()]);
        assert!(whole.is_empty() && bk.is_none() && dirs.is_empty() && reserved.is_empty());
        assert!(!flag.load(Ordering::Relaxed));

        // Explicit cancel must clear both active flag and in-flight set.
        ctrl.cancel();
        assert!(flag.load(Ordering::Relaxed));
        assert!(ctrl.in_flight.lock().unwrap().is_empty());
    }

    #[test]
    fn budget_cap_and_cancellation_stop_early() {
        assert_eq!(compute_budget_bytes(Some(512 * 1024 * 1024)), 0);
        assert_eq!(
            compute_budget_bytes(Some(16 * 1024 * 1024 * 1024)),
            MAX_BUDGET_BYTES
        );
        assert_eq!(
            compute_budget_bytes(Some(2 * 1024 * 1024 * 1024)),
            (2 * 1024 * 1024 * 1024) / 10
        );
        assert_eq!(compute_budget_bytes(None), FALLBACK_BUDGET_BYTES);

        let dir = std::env::temp_dir().join(format!("dayz-warmup-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("mod.pbo"), vec![1u8; 4096]).unwrap();
        fs::write(dir.join("mod.pbo.key.bisign"), vec![2u8; 512]).unwrap();

        let cancel = AtomicBool::new(true);
        let cancelled_stats = prewarm_dirs(std::slice::from_ref(&dir), 1024 * 1024, &cancel);
        assert!(cancelled_stats.cancelled);
        assert_eq!(cancelled_stats.bytes, 0);

        let zero_budget = prewarm_dirs(std::slice::from_ref(&dir), 0, &AtomicBool::new(false));
        assert!(zero_budget.budget_hit);
        assert_eq!(zero_budget.bytes, 0);

        let ok_stats = prewarm_dirs(std::slice::from_ref(&dir), 1024 * 1024, &AtomicBool::new(false));
        assert!(!ok_stats.cancelled);
        assert!(!ok_stats.budget_hit);
        assert_eq!(ok_stats.pbos, 1);
        assert_eq!(ok_stats.bisigns, 1);
        assert_eq!(ok_stats.bytes, 4608);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "Read-only benchmark warming base binaries, vanilla/DLC addons, and all Workshop PBO boot sets (cold vs cached range index)"]
    fn benchmark_installed_pbo_warmup() {
        let game = crate::locator::GamePaths::locate().unwrap().game_dir;
        let bins = base_game_binaries(&game);
        let mut dirs = base_game_pbo_dirs(&game);
        let ws = game
            .ancestors()
            .nth(2)
            .unwrap()
            .join("workshop/content/221100");
        if let Ok(rd) = fs::read_dir(&ws) {
            for entry in rd.flatten() {
                let addons = entry.path().join("addons");
                if addons.is_dir() {
                    dirs.push(addons);
                }
            }
        }
        let budget = compute_budget_bytes(available_physical_bytes());
        // Clear in-memory cache so pass 1 measures cold parsing + warming cleanly.
        {
            let mut g = range_cache().lock().unwrap();
            g.entries.clear();
            g.loaded = true;
            g.dirty = false;
        }
        let s1 = prewarm_targets(&bins, &dirs, budget, &AtomicBool::new(false), true, |_| {});
        let s2 = prewarm_targets(&bins, &dirs, budget, &AtomicBool::new(false), true, |_| {});
        println!(
            "Warmup pass 1 (cold parse, budget {:.0} MB): {} bins, {} folders, {} PBOs ({} cached), {} .bisign, {:.1} MB in {:?} (budget_hit={})",
            budget as f64 / (1024.0 * 1024.0),
            s1.binaries,
            s1.folders,
            s1.pbos,
            s1.cache_hits,
            s1.bisigns,
            s1.bytes as f64 / (1024.0 * 1024.0),
            s1.elapsed,
            s1.budget_hit
        );
        println!(
            "Warmup pass 2 (cached ranges, budget {:.0} MB): {} bins, {} folders, {} PBOs ({} cached), {} .bisign, {:.1} MB in {:?} (budget_hit={})",
            budget as f64 / (1024.0 * 1024.0),
            s2.binaries,
            s2.folders,
            s2.pbos,
            s2.cache_hits,
            s2.bisigns,
            s2.bytes as f64 / (1024.0 * 1024.0),
            s2.elapsed,
            s2.budget_hit
        );
        assert!(!s1.cancelled && !s2.cancelled);
        assert!(s2.pbos > 0 && s2.cache_hits > 0);
    }
}
