//! Live in-launcher Workshop download progress, EMA speed, and ETA tracker.
use rustc_hash::{FxHashMap, FxHashSet};
use std::time::{Duration, Instant};
use steamworks::{ItemState, PublishedFileId};

#[derive(Clone, Debug)]
pub struct ItemDownload {
    pub id: u64,
    pub downloaded: u64,
    pub total: u64,
    pub downloading: bool,
    pub pending: bool,
    pub needs_update: bool,
    pub speed_bps: f64,
}

struct Entry {
    info: ItemDownload,
    prev_bytes: u64,
    prev_sample: Instant,
}

#[derive(Default)]
pub struct DownloadTracker {
    items: FxHashMap<u64, Entry>,
    pub total_speed_bps: f64,
    pub total_downloaded: u64,
    pub total_bytes: u64,
    pub active_count: usize,
    pub queued_count: usize,
    pub update_count: usize,
    last_poll: Option<Instant>,
}

impl DownloadTracker {
    pub fn poll(
        &mut self,
        client: &steamworks::Client,
        ids: impl IntoIterator<Item = u64>,
        fast: bool,
    ) {
        let interval = if fast || self.active_count > 0 || self.queued_count > 0 {
            Duration::from_millis(250)
        } else {
            Duration::from_millis(2000)
        };
        if self.last_poll.is_some_and(|t| t.elapsed() < interval) {
            return;
        }
        let now = Instant::now();
        self.last_poll = Some(now);
        let ugc = client.ugc();
        let mut seen = FxHashSet::default();
        for id in ids {
            if id == 0 || !seen.insert(id) {
                continue;
            }
            let file = PublishedFileId(id);
            let state = ugc.item_state(file);
            let downloading = state.contains(ItemState::DOWNLOADING);
            let pending = state.contains(ItemState::DOWNLOAD_PENDING);
            let needs_update = state.contains(ItemState::NEEDS_UPDATE);
            if !downloading && !pending && !needs_update {
                self.items.remove(&id);
                continue;
            }
            let progress = if downloading || pending {
                ugc.item_download_info(file)
            } else {
                None
            };
            self.apply_sample(id, downloading, pending, needs_update, progress, now);
        }
        self.items.retain(|id, _| seen.contains(id));
        self.recompute();
    }

    pub fn apply_sample(
        &mut self,
        id: u64,
        downloading: bool,
        pending: bool,
        needs_update: bool,
        progress: Option<(u64, u64)>,
        now: Instant,
    ) {
        let (downloaded, total) = progress.unwrap_or((0, 0));
        match self.items.get_mut(&id) {
            Some(entry) => {
                let reset =
                    (total > 0 && entry.info.total > 0 && total != entry.info.total)
                        || downloaded < entry.prev_bytes;
                if reset {
                    entry.info.speed_bps = 0.0;
                    entry.prev_bytes = downloaded;
                    entry.prev_sample = now;
                } else {
                    let dt = now.duration_since(entry.prev_sample).as_secs_f64();
                    if dt >= 0.1 {
                        let instant_bps =
                            downloaded.saturating_sub(entry.prev_bytes) as f64 / dt;
                        entry.info.speed_bps = if entry.info.speed_bps <= 0.0 {
                            instant_bps
                        } else {
                            0.35 * instant_bps + 0.65 * entry.info.speed_bps
                        };
                        entry.prev_bytes = downloaded;
                        entry.prev_sample = now;
                    }
                }
                entry.info.downloaded = downloaded;
                entry.info.total = total;
                entry.info.downloading = downloading;
                entry.info.pending = pending;
                entry.info.needs_update = needs_update;
            }
            None => {
                self.items.insert(
                    id,
                    Entry {
                        info: ItemDownload {
                            id,
                            downloaded,
                            total,
                            downloading,
                            pending,
                            needs_update,
                            speed_bps: 0.0,
                        },
                        prev_bytes: downloaded,
                        prev_sample: now,
                    },
                );
            }
        }
    }

    pub fn recompute(&mut self) {
        let mut active = 0usize;
        let mut queued = 0usize;
        let mut updates = 0usize;
        let mut dl = 0u64;
        let mut tot = 0u64;
        let mut speed = 0.0f64;
        for entry in self.items.values() {
            let i = &entry.info;
            if i.downloading {
                active += 1;
                dl = dl.saturating_add(i.downloaded);
                tot = tot.saturating_add(i.total);
                speed += i.speed_bps;
            } else if i.pending {
                queued += 1;
                dl = dl.saturating_add(i.downloaded);
                tot = tot.saturating_add(i.total);
            }
            if i.needs_update && !i.downloading && !i.pending {
                updates += 1;
            }
        }
        self.active_count = active;
        self.queued_count = queued;
        self.update_count = updates;
        self.total_downloaded = dl;
        self.total_bytes = tot;
        self.total_speed_bps = speed;
    }

    #[inline]
    pub fn get(&self, id: u64) -> Option<&ItemDownload> {
        self.items.get(&id).map(|e| &e.info)
    }

    pub fn outdated_ids(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .items
            .values()
            .filter(|e| e.info.needs_update && !e.info.downloading && !e.info.pending)
            .map(|e| e.info.id)
            .collect();
        ids.sort_unstable();
        ids
    }

    #[inline]
    pub fn has_activity(&self) -> bool {
        self.active_count > 0 || self.queued_count > 0
    }

    pub fn footer_summary(&self) -> Option<String> {
        if self.active_count > 0 {
            let label = if self.active_count == 1 {
                "1 mod".to_owned()
            } else {
                format!("{} mods", self.active_count)
            };
            let mut msg = format!("Downloading {label}");
            if self.total_bytes > 0 {
                let pct = ((self.total_downloaded as f64 / self.total_bytes as f64) * 100.0)
                    .clamp(0.0, 100.0);
                msg.push_str(&format!(
                    " · {pct:.0}% ({} / {})",
                    format_bytes(self.total_downloaded),
                    format_bytes(self.total_bytes)
                ));
            }
            if self.total_speed_bps >= 1024.0 {
                msg.push_str(&format!(" · {}", format_speed(self.total_speed_bps)));
                if self.total_bytes > self.total_downloaded {
                    if let Some(eta) = format_eta(
                        self.total_bytes - self.total_downloaded,
                        self.total_speed_bps,
                    ) {
                        msg.push_str(&format!(" · ETA {eta}"));
                    }
                }
            }
            Some(msg)
        } else if self.queued_count > 0 {
            Some(format!(
                "Workshop queue · {} {} pending…",
                self.queued_count,
                if self.queued_count == 1 { "item" } else { "items" }
            ))
        } else {
            None
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_speed(bps: f64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    if bps >= MB {
        format!("{:.1} MB/s", bps / MB)
    } else if bps >= KB {
        format!("{:.0} KB/s", bps / KB)
    } else {
        format!("{bps:.0} B/s")
    }
}

pub fn format_eta(remaining: u64, bps: f64) -> Option<String> {
    if bps < 1024.0 {
        return None;
    }
    let secs = (remaining as f64 / bps).ceil().min(86_400.0 * 7.0) as u64;
    if secs >= 3600 {
        Some(format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60))
    } else if secs >= 60 {
        Some(format!("{}m {:02}s", secs / 60, secs % 60))
    } else {
        Some(format!("{secs}s"))
    }
}

pub fn format_relative_age(timestamp: u32, now_unix: u64) -> String {
    if timestamp == 0 {
        return "Unknown".to_owned();
    }
    let age = now_unix.saturating_sub(u64::from(timestamp));
    if age < 60 {
        "Updated just now".to_owned()
    } else if age < 3600 {
        format!("Updated {}m ago", age / 60)
    } else if age < 86_400 {
        format!("Updated {}h ago", age / 3600)
    } else {
        format!("Updated {}d ago", age / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bytes_speed_and_eta() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024 / 2), "1.50 GB");
        assert_eq!(format_speed(10.0 * 1024.0 * 1024.0), "10.0 MB/s");
        assert_eq!(format_eta(45 * 1024, 1024.0).as_deref(), Some("45s"));
        assert_eq!(format_eta(134 * 1024, 1024.0).as_deref(), Some("2m 14s"));
        assert_eq!(format_eta(3900 * 1024, 1024.0).as_deref(), Some("1h 05m"));
        assert!(format_eta(1000, 100.0).is_none());
    }

    #[test]
    fn ema_speed_reset_and_footer_summary() {
        let mut tracker = DownloadTracker::default();
        assert!(tracker.footer_summary().is_none());

        let t0 = Instant::now();
        tracker.apply_sample(100, false, true, false, Some((0, 1000)), t0);
        tracker.recompute();
        assert_eq!(
            tracker.footer_summary().as_deref(),
            Some("Workshop queue · 1 item pending…")
        );

        let total = 200 * 1024 * 1024;
        tracker.apply_sample(100, true, false, false, Some((0, total)), t0);
        tracker.apply_sample(
            100,
            true,
            false,
            false,
            Some((50 * 1024 * 1024, total)),
            t0 + Duration::from_secs(1),
        );
        tracker.recompute();
        let summary = tracker.footer_summary().unwrap();
        assert!(summary.contains("Downloading 1 mod"));
        assert!(summary.contains("25%"));
        assert!(summary.contains("50.0 MB/s"));
        assert!(summary.contains("ETA 3s"));

        // Changing total resets EMA speed cleanly.
        tracker.apply_sample(
            100,
            true,
            false,
            false,
            Some((1024, total + 1024)),
            t0 + Duration::from_secs(2),
        );
        assert_eq!(tracker.get(100).unwrap().speed_bps, 0.0);
    }

    #[test]
    fn outdated_ids_and_relative_age() {
        let mut tracker = DownloadTracker::default();
        let t0 = Instant::now();
        tracker.apply_sample(300, false, false, true, None, t0);
        tracker.apply_sample(100, false, false, true, None, t0);
        tracker.apply_sample(200, true, false, true, Some((10, 100)), t0);
        tracker.apply_sample(250, false, true, true, None, t0);
        assert_eq!(tracker.outdated_ids(), vec![100, 300]);
        assert_eq!(format_relative_age(0, 10_000), "Unknown");
        assert_eq!(format_relative_age(9_970, 10_000), "Updated just now");
        assert_eq!(format_relative_age(9_160, 10_000), "Updated 14m ago");
        assert_eq!(format_relative_age(10_000, 10_000 + 3 * 3600), "Updated 3h ago");
        assert_eq!(
            format_relative_age(10_000, 10_000 + 5 * 86_400),
            "Updated 5d ago"
        );
    }
}
