//! Zero-overhead startup stage timing and atomic runtime telemetry for the
//! optional Performance HUD (`Options -> Launcher Options` or `Ctrl+Shift+P`).
use std::sync::{
    atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    OnceLock,
};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();

pub static ELEVATION_MS: AtomicU64 = AtomicU64::new(u64::MAX);
pub static PATHS_MS: AtomicU64 = AtomicU64::new(u64::MAX);
pub static WINDOW_CREATE_MS: AtomicU64 = AtomicU64::new(u64::MAX);
pub static FIRST_FRAME_MS: AtomicU64 = AtomicU64::new(u64::MAX);
pub static STEAM_INIT_MS: AtomicU64 = AtomicU64::new(u64::MAX);
pub static ART_READY_MS: AtomicU64 = AtomicU64::new(u64::MAX);
pub static MODS_READY_MS: AtomicU64 = AtomicU64::new(u64::MAX);
pub static CATALOGS_READY_MS: AtomicU64 = AtomicU64::new(u64::MAX);

pub static FRAME_US_EMA: AtomicU64 = AtomicU64::new(0);
pub static UDP_SENT: AtomicU64 = AtomicU64::new(0);
pub static UDP_RECV: AtomicU64 = AtomicU64::new(0);
pub static UDP_INFLIGHT: AtomicUsize = AtomicUsize::new(0);
pub static UDP_TIMEOUTS: AtomicU64 = AtomicU64::new(0);
pub static HASH_BYTES: AtomicU64 = AtomicU64::new(0);
pub static HASH_US: AtomicU64 = AtomicU64::new(0);
pub static FILTER_US: AtomicU64 = AtomicU64::new(0);

#[inline]
pub fn init() {
    let _ = START.get_or_init(Instant::now);
}

#[inline]
pub fn elapsed_ms() -> u64 {
    START
        .get()
        .map_or(0, |t| t.elapsed().as_millis().min(u64::MAX as u128) as u64)
}

#[inline]
pub fn mark(slot: &AtomicU64) -> u64 {
    let ms = elapsed_ms();
    let _ = slot.compare_exchange(u64::MAX, ms, Relaxed, Relaxed);
    ms
}

#[inline]
pub fn record_frame_us(us: u64) {
    let prev = FRAME_US_EMA.load(Relaxed);
    let next = if prev == 0 {
        us
    } else {
        (prev * 7 + us) / 8
    };
    FRAME_US_EMA.store(next, Relaxed);
}

#[inline]
pub fn record_hash(bytes: u64, us: u64) {
    if bytes > 0 && us > 0 {
        HASH_BYTES.store(bytes, Relaxed);
        HASH_US.store(us, Relaxed);
    }
}

pub fn startup_summary() -> String {
    let fmt = |v: &AtomicU64| {
        let n = v.load(Relaxed);
        if n == u64::MAX {
            "-".to_owned()
        } else {
            format!("{n}ms")
        }
    };
    format!(
        "startup: elev={} paths={} win={} f1={} steam={} art={} mods={} cat={}",
        fmt(&ELEVATION_MS),
        fmt(&PATHS_MS),
        fmt(&WINDOW_CREATE_MS),
        fmt(&FIRST_FRAME_MS),
        fmt(&STEAM_INIT_MS),
        fmt(&ART_READY_MS),
        fmt(&MODS_READY_MS),
        fmt(&CATALOGS_READY_MS),
    )
}
