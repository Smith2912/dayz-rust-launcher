//! Pre-join telemetry helpers: sunrise/sunset countdown from A2S tags,
//! on-demand 5-packet A2S ping/jitter/loss stability probe, and pre-join
//! Workshop missing-mod download size + drive free-space guard.
use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rustc_hash::FxHashMap;
use steamworks::{Client, PublishedFileId};

const INFO_REQUEST: &[u8] = b"\xff\xff\xff\xffTSource Engine Query\0";
const DAY_START_MINS: u16 = 6 * 60; // 06:00 (matches browser.rs)
const NIGHT_START_MINS: u16 = 19 * 60; // 19:00 (matches browser.rs)
const LOW_SPACE_MARGIN_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB

// ---------------------------------------------------------------------------
// Sunrise / Sunset countdown
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SunCountdown {
    pub time_label: String,
    pub is_day: bool,
    pub target_event: &'static str,
    pub real_minutes: u32,
}

impl SunCountdown {
    pub fn format_duration(mins: u32) -> String {
        if mins < 60 {
            format!("~{mins}m")
        } else {
            let h = mins / 60;
            let m = mins % 60;
            if m == 0 {
                format!("~{h}h")
            } else {
                format!("~{h}h {m}m")
            }
        }
    }

    pub fn short_label(&self) -> String {
        format!(
            "{} ({} in {})",
            self.time_label,
            self.target_event,
            Self::format_duration(self.real_minutes)
        )
    }

    pub fn tooltip(&self) -> String {
        let phase = if self.is_day { "Day" } else { "Night" };
        format!(
            "{phase} ({}) · {} in {}",
            self.time_label,
            self.target_event,
            Self::format_duration(self.real_minutes)
        )
    }
}

pub fn parse_server_time_and_accel(tags: &str) -> Option<(u16, f32, f32)> {
    let last_tag = tags.rsplit(',').next()?.trim();
    let (hs, ms) = last_tag.split_once(':')?;
    let h = hs.parse::<u8>().ok()?;
    let m = ms.parse::<u8>().ok()?;
    if h >= 24 || m >= 60 {
        return None;
    }
    let mut day_acc = 1.0f32;
    let mut night_acc = 1.0f32;
    for part in tags.split(',') {
        let p = part.trim();
        if let Some(v) = p.strip_prefix("etm") {
            if let Ok(parsed) = v.parse::<f32>() {
                if parsed.is_finite() && parsed > 0.0 {
                    day_acc = parsed.clamp(0.1, 64.0);
                }
            }
        } else if let Some(v) = p.strip_prefix("entm") {
            if let Ok(parsed) = v.parse::<f32>() {
                if parsed.is_finite() && parsed > 0.0 {
                    night_acc = parsed.clamp(0.1, 64.0);
                }
            }
        }
    }
    Some((u16::from(h) * 60 + u16::from(m), day_acc, night_acc))
}

pub fn sun_countdown(tags: &str) -> Option<SunCountdown> {
    let (mins, day_acc, night_acc) = parse_server_time_and_accel(tags)?;
    let h = mins / 60;
    let m = mins % 60;
    let time_label = format!("{h:02}:{m:02}");
    let is_day = (DAY_START_MINS..NIGHT_START_MINS).contains(&mins);
    let (target_event, real_minutes) = if is_day {
        let rem_ig = f32::from(NIGHT_START_MINS - mins);
        ("Sunset", (rem_ig / day_acc).round().max(1.0) as u32)
    } else {
        let rem_ig = if mins >= NIGHT_START_MINS {
            1440 - mins + DAY_START_MINS
        } else {
            DAY_START_MINS - mins
        };
        let eff_night = (day_acc * night_acc).clamp(0.1, 4096.0);
        (
            "Sunrise",
            (f32::from(rem_ig) / eff_night).round().max(1.0) as u32,
        )
    };
    Some(SunCountdown {
        time_label,
        is_day,
        target_event,
        real_minutes,
    })
}

// ---------------------------------------------------------------------------
// 5-packet A2S ping / jitter / packet-loss stability probe
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StabilityGrade {
    Stable,
    Moderate,
    Unstable,
    Unreachable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PingProbeResult {
    pub sent: u8,
    pub received: u8,
    pub min_ms: u32,
    pub avg_ms: u32,
    pub max_ms: u32,
    pub jitter_ms: u32,
    pub samples_ms: Vec<Option<u32>>,
}

impl PingProbeResult {
    pub fn from_samples(samples_ms: Vec<Option<u32>>) -> Self {
        let sent = samples_ms.len().min(u8::MAX as usize) as u8;
        let ok: Vec<u32> = samples_ms.iter().copied().flatten().collect();
        if ok.is_empty() {
            return Self {
                sent,
                received: 0,
                min_ms: 0,
                avg_ms: 0,
                max_ms: 0,
                jitter_ms: 0,
                samples_ms,
            };
        }
        let received = ok.len().min(u8::MAX as usize) as u8;
        let min_ms = *ok.iter().min().unwrap_or(&0);
        let max_ms = *ok.iter().max().unwrap_or(&0);
        let sum: u64 = ok.iter().map(|&v| u64::from(v)).sum();
        let avg_ms = ((sum + (ok.len() as u64 / 2)) / ok.len() as u64) as u32;
        let jitter_ms = if ok.len() >= 2 {
            let mut diffs = 0u64;
            let mut count = 0u64;
            for pair in ok.windows(2) {
                diffs += u64::from(pair[0].abs_diff(pair[1]));
                count += 1;
            }
            ((diffs + count / 2) / count) as u32
        } else {
            0
        };
        Self {
            sent,
            received,
            min_ms,
            avg_ms,
            max_ms,
            jitter_ms,
            samples_ms,
        }
    }

    pub fn loss_pct(&self) -> u8 {
        if self.sent == 0 {
            return 0;
        }
        let lost = u32::from(self.sent.saturating_sub(self.received));
        ((lost * 100 + u32::from(self.sent) / 2) / u32::from(self.sent)).min(100) as u8
    }

    pub fn grade(&self) -> StabilityGrade {
        if self.received == 0 {
            return StabilityGrade::Unreachable;
        }
        let loss = self.loss_pct();
        if loss >= 20 || self.jitter_ms >= 30 || self.max_ms >= 250 {
            StabilityGrade::Unstable
        } else if loss > 0 || self.jitter_ms >= 12 || self.max_ms >= 160 {
            StabilityGrade::Moderate
        } else {
            StabilityGrade::Stable
        }
    }

    pub fn summary(&self) -> String {
        let label = match self.grade() {
            StabilityGrade::Stable => "Stable",
            StabilityGrade::Moderate => "Moderate",
            StabilityGrade::Unstable => "Unstable",
            StabilityGrade::Unreachable => return format!("Unreachable ({}/{} lost)", self.sent, self.sent),
        };
        format!(
            "{label} · avg {}ms · jit {}ms · {}% loss",
            self.avg_ms,
            self.jitter_ms,
            self.loss_pct()
        )
    }
}

fn probe_once(sock: &UdpSocket) -> Option<u32> {
    let mut buf = [0u8; 1400];
    let t0 = Instant::now();
    sock.send(INFO_REQUEST).ok()?;
    let (n, mut t_start) = (sock.recv(&mut buf).ok()?, t0);
    if n == 9 && buf.starts_with(b"\xff\xff\xff\xffA") {
        let mut req = Vec::with_capacity(INFO_REQUEST.len() + 4);
        req.extend_from_slice(INFO_REQUEST);
        req.extend_from_slice(&buf[5..9]);
        t_start = Instant::now();
        sock.send(&req).ok()?;
        let n2 = sock.recv(&mut buf).ok()?;
        if n2 >= 6 && buf.starts_with(b"\xff\xff\xff\xffI") {
            return Some(t_start.elapsed().as_millis().min(u32::MAX as u128) as u32);
        }
        return None;
    }
    if n >= 6 && buf.starts_with(b"\xff\xff\xff\xffI") {
        return Some(t_start.elapsed().as_millis().min(u32::MAX as u128) as u32);
    }
    None
}

pub fn probe_server_a2s(ip: Ipv4Addr, query_port: u16) -> PingProbeResult {
    const COUNT: usize = 5;
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
        return PingProbeResult::from_samples(vec![None; COUNT]);
    };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(1100)));
    if sock.connect(SocketAddrV4::new(ip, query_port)).is_err() {
        return PingProbeResult::from_samples(vec![None; COUNT]);
    }
    let mut samples = Vec::with_capacity(COUNT);
    for i in 0..COUNT {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(160));
        }
        samples.push(probe_once(&sock));
    }
    PingProbeResult::from_samples(samples)
}

// ---------------------------------------------------------------------------
// Pre-join download size & Workshop drive free-space guard
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadEstimate {
    pub sizes: FxHashMap<u64, u64>,
    pub free_bytes: Option<u64>,
    pub drive_label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskHealth {
    Ok,
    Low,
    Insufficient,
}

impl DownloadEstimate {
    pub fn summary_for(&self, missing: &HashSet<u64>) -> Option<(DiskHealth, String)> {
        if missing.is_empty() {
            return None;
        }
        let mut total = 0u64;
        let mut known = 0usize;
        for id in missing {
            if let Some(&bytes) = self.sizes.get(id) {
                if bytes > 0 {
                    total = total.saturating_add(bytes);
                    known += 1;
                }
            }
        }
        let size_part = if known == 0 {
            format!("{} missing mods (size unavailable)", missing.len())
        } else if known < missing.len() {
            format!(
                "Est. download: {}+ ({known}/{} sizes reported)",
                super::downloads::format_bytes(total),
                missing.len()
            )
        } else {
            format!(
                "Est. download: {} ({} missing)",
                super::downloads::format_bytes(total),
                missing.len()
            )
        };
        let Some(free) = self.free_bytes else {
            return Some((DiskHealth::Ok, size_part));
        };
        let drive = if self.drive_label.is_empty() {
            "disk"
        } else {
            self.drive_label.as_str()
        };
        let free_str = super::downloads::format_bytes(free);
        let (health, suffix) = if known > 0 && free < total {
            (
                DiskHealth::Insufficient,
                format!("INSUFFICIENT SPACE — {free_str} free on {drive}"),
            )
        } else if known > 0 && free < total.saturating_add(LOW_SPACE_MARGIN_BYTES) {
            (
                DiskHealth::Low,
                format!("Low space — {free_str} free on {drive}"),
            )
        } else {
            (DiskHealth::Ok, format!("{free_str} free on {drive}"))
        };
        Some((health, format!("{size_part} · {suffix}")))
    }
}

fn drive_label_for(path: &Path) -> String {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return format!("{}:\\", (bytes[0] as char).to_ascii_uppercase());
    }
    String::new()
}

fn existing_anchor(path: &Path) -> &Path {
    path.ancestors()
        .find(|p| p.exists())
        .unwrap_or(path)
}

pub fn disk_free_space_at(target: &Path) -> (Option<u64>, String) {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let anchor = existing_anchor(target);
    let drive = drive_label_for(anchor);
    let wide: Vec<u16> = anchor
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free_avail),
            None,
            None,
        )
    }
    .is_ok();
    (ok.then_some(free_avail), drive)
}

pub fn disk_free_space(game_dir: &Path) -> (Option<u64>, String) {
    if let Some(ws) = crate::cleaner::workshop_root(game_dir) {
        return disk_free_space_at(&ws);
    }
    disk_free_space_at(game_dir)
}

pub fn query_missing_sizes(client: Option<&Client>, missing_ids: &[u64]) -> FxHashMap<u64, u64> {
    let mut out = FxHashMap::default();
    let Some(client) = client else {
        return out;
    };
    if missing_ids.is_empty() {
        return out;
    }
    let ugc = client.ugc();
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut receivers = Vec::new();
    for chunk in missing_ids.chunks(50) {
        let ids: Vec<PublishedFileId> = chunk.iter().copied().map(PublishedFileId).collect();
        if let Ok(query) = ugc.query_items(ids) {
            let (tx, rx) = mpsc::channel();
            query.set_allow_cached_response(300).fetch(move |reply| {
                let mut rows = Vec::new();
                if let Ok(page) = reply {
                    for i in 0..page.returned_results() {
                        if let Some(item) = page.get(i) {
                            if item.file_size > 0 {
                                rows.push((item.published_file_id.0, u64::from(item.file_size)));
                            }
                        }
                    }
                }
                let _ = tx.send(rows);
            });
            receivers.push(rx);
        }
    }
    for rx in receivers {
        let wait = deadline.saturating_duration_since(Instant::now());
        if let Ok(rows) = rx.recv_timeout(wait) {
            for (id, size) in rows {
                out.insert(id, size);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_countdown_day_and_night_acceleration() {
        // 14:20 = 860 mins; sunset 19:00 = 1140; rem = 280 / 12 = 23.33 -> 23m
        let day = sun_countdown("battleye,etm12,14:20").expect("day countdown");
        assert!(day.is_day);
        assert_eq!(day.target_event, "Sunset");
        assert_eq!(day.real_minutes, 23);
        assert_eq!(day.short_label(), "14:20 (Sunset in ~23m)");
        assert_eq!(day.tooltip(), "Day (14:20) · Sunset in ~23m");

        // 22:00 = 1320 mins; sunrise 06:00 next day = 480 ig mins; eff = 6*2 = 12 -> 40m
        let night = sun_countdown("battleye,etm6,entm2,22:00").expect("night countdown");
        assert!(!night.is_day);
        assert_eq!(night.target_event, "Sunrise");
        assert_eq!(night.real_minutes, 40);
        assert_eq!(night.tooltip(), "Night (22:00) · Sunrise in ~40m");

        // 02:00 = 120 mins; sunrise 06:00 = 240 ig mins; default accel 1 -> 4h
        let early = sun_countdown("battleye,02:00").expect("early morning");
        assert!(!early.is_day);
        assert_eq!(early.target_event, "Sunrise");
        assert_eq!(early.real_minutes, 240);
        assert_eq!(early.short_label(), "02:00 (Sunrise in ~4h)");

        // Missing or invalid time
        assert!(sun_countdown("battleye,etm6").is_none());
        assert!(sun_countdown("battleye,25:00").is_none());
        assert!(sun_countdown("battleye,12:60").is_none());
    }

    #[test]
    fn ping_probe_stats_and_grades() {
        let stable = PingProbeResult::from_samples(vec![
            Some(42),
            Some(44),
            Some(43),
            Some(45),
            Some(41),
        ]);
        assert_eq!(stable.sent, 5);
        assert_eq!(stable.received, 5);
        assert_eq!(stable.min_ms, 41);
        assert_eq!(stable.max_ms, 45);
        assert_eq!(stable.avg_ms, 43);
        assert_eq!(stable.jitter_ms, 2);
        assert_eq!(stable.loss_pct(), 0);
        assert_eq!(stable.grade(), StabilityGrade::Stable);

        let moderate = PingProbeResult::from_samples(vec![
            Some(60),
            Some(75),
            Some(58),
            Some(72),
            Some(60),
        ]);
        assert_eq!(moderate.grade(), StabilityGrade::Moderate);

        let lossy = PingProbeResult::from_samples(vec![
            Some(50),
            None,
            Some(52),
            Some(51),
            Some(49),
        ]);
        assert_eq!(lossy.loss_pct(), 20);
        assert_eq!(lossy.grade(), StabilityGrade::Unstable);

        let dead = PingProbeResult::from_samples(vec![None; 5]);
        assert_eq!(dead.loss_pct(), 100);
        assert_eq!(dead.grade(), StabilityGrade::Unreachable);
        assert!(dead.summary().contains("Unreachable"));
    }

    #[test]
    fn ping_probe_local_udp_challenge_round_trip() {
        let server = UdpSocket::bind("127.0.0.1:0").expect("bind");
        server
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        let port = server.local_addr().expect("addr").port();
        let handle = std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            for _ in 0..5 {
                let (n, peer) = server.recv_from(&mut buf).expect("recv query");
                assert_eq!(&buf[..n], INFO_REQUEST);
                server.send_to(b"\xff\xff\xff\xffAABCD", peer).expect("challenge");
                let (n2, peer2) = server.recv_from(&mut buf).expect("recv challenge");
                assert_eq!(peer, peer2);
                assert_eq!(&buf[..n2], b"\xff\xff\xff\xffTSource Engine Query\x00ABCD");
                server
                    .send_to(
                        b"\xff\xff\xff\xffI\x11Mock\0cherno\0dayz\0DayZ\0\x34\x12\x01\x3c\0",
                        peer,
                    )
                    .expect("info");
            }
        });
        let res = probe_server_a2s(Ipv4Addr::LOCALHOST, port);
        handle.join().expect("server thread");
        assert_eq!(res.sent, 5);
        assert_eq!(res.received, 5);
        assert_eq!(res.loss_pct(), 0);
        assert_eq!(res.grade(), StabilityGrade::Stable);
    }

    #[test]
    fn download_estimate_disk_guard_thresholds() {
        let mut sizes = FxHashMap::default();
        sizes.insert(1, 2 * 1024 * 1024 * 1024); // 2 GiB
        sizes.insert(2, 512 * 1024 * 1024); // 0.5 GiB
        let missing = HashSet::from([1u64, 2u64]);

        let ok_est = DownloadEstimate {
            sizes: sizes.clone(),
            free_bytes: Some(10 * 1024 * 1024 * 1024),
            drive_label: "C:\\".into(),
        };
        let (h, msg) = ok_est.summary_for(&missing).expect("ok");
        assert_eq!(h, DiskHealth::Ok);
        assert!(msg.contains("2.50 GB") && msg.contains("C:\\"));

        let low_est = DownloadEstimate {
            sizes: sizes.clone(),
            free_bytes: Some(3 * 1024 * 1024 * 1024),
            drive_label: "C:\\".into(),
        };
        assert_eq!(low_est.summary_for(&missing).expect("low").0, DiskHealth::Low);

        let ins_est = DownloadEstimate {
            sizes,
            free_bytes: Some(1024 * 1024 * 1024),
            drive_label: "C:\\".into(),
        };
        let (h_ins, msg_ins) = ins_est.summary_for(&missing).expect("ins");
        assert_eq!(h_ins, DiskHealth::Insufficient);
        assert!(msg_ins.contains("INSUFFICIENT SPACE"));

        let mut partial = FxHashMap::default();
        partial.insert(1, 100 * 1024 * 1024);
        let p_est = DownloadEstimate {
            sizes: partial,
            free_bytes: Some(50 * 1024 * 1024 * 1024),
            drive_label: "D:\\".into(),
        };
        let (_, p_msg) = p_est.summary_for(&missing).expect("partial");
        assert!(p_msg.contains("+") && p_msg.contains("1/2 sizes reported"));
    }

    #[test]
    fn disk_free_space_reads_local_drive() {
        let (free, label) = disk_free_space_at(&std::env::temp_dir());
        assert!(free.unwrap_or(0) > 0);
        assert!(!label.is_empty());
    }
}
