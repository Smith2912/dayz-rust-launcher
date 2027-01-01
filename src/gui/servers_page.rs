//! Live server browser and join review. Endpoints belong in details and search.
use super::typography::DisplayText;
#[cfg(test)]
use std::net::UdpSocket;
#[cfg(test)]
use std::time::Instant;
use std::time::Duration;

use eframe::egui;

#[derive(Default, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ServerRow {
    pub ip: String,
    pub port: u32,
    pub name: Option<String>,
    pub map: String,
    pub players: Option<u32>,
    pub max_players: Option<u32>,
    pub ping_ms: Option<u32>,
    pub fav: bool,
    pub locked: bool,
    pub query: String,
    pub tags: String,
    pub version: String,
    #[serde(skip)]
    pub index: super::browser::RowIndex,
    #[serde(skip)]
    pub indexed: bool,
}

/// Load ip:port list from %LOCALAPPDATA%\DayZ Launcher\<file> (same cache the
/// vanilla launcher keeps; Servers.Official.json / Servers.Monetized.json).
pub fn load_list(file: &str) -> Vec<ServerRow> {
    let path = crate::settings::Settings::appdata_dir().join(file);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let v: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let arr = v.as_array().cloned().unwrap_or_default();
    arr.iter()
        .filter_map(|e| {
            let ip = e.get("ip_address")?.as_str()?.to_string();
            let port = e.get("port")?.as_str()?.parse().ok()?;
            Some(ServerRow {
                ip,
                port,
                name: None,
                map: String::new(),
                players: None,
                max_players: None,
                ping_ms: None,
                ..Default::default()
            })
        })
        .collect()
}

impl ServerRow {
    pub(super) fn display_name(&self) -> Option<&str> {
        let value = self.name.as_deref()?.trim();
        if value.is_empty()
            || value.parse::<std::net::IpAddr>().is_ok()
            || value.parse::<std::net::SocketAddr>().is_ok()
        {
            None
        } else {
            Some(value)
        }
    }
    pub(super) fn required_dlc(&self) -> Option<(u32, &'static str)> {
        match self.map.to_ascii_lowercase().as_str() {
            "sakhal" => Some((2968040, "DayZ Frostline")),
            "nasdara" => Some((3816030, "DayZ Badlands")),
            _ => None,
        }
    }
}

/// Existing first-page detail lookup. A known Steam query port takes
/// precedence over the game port fallback used for the two-column cache.
#[cfg(test)]
type Info = (String, String, u32, u32, u32);
#[cfg(test)]
const INFO_REQUEST: &[u8] = b"\xff\xff\xff\xffTSource Engine Query\0";

#[cfg(test)]
fn parse_info(packet: &[u8], ping: u32) -> Option<Info> {
    let body = packet.strip_prefix(b"\xff\xff\xff\xffI")?.get(1..)?;
    let mut fields = body.splitn(5, |&b| b == 0);
    let name = String::from_utf8_lossy(fields.next()?).into_owned();
    let map = String::from_utf8_lossy(fields.next()?).into_owned();
    fields.next()?; // game folder
    fields.next()?; // game description
    let numbers = fields.next()?; // little-endian app id, then players, slots, bots
    if name.is_empty() {
        return None;
    }
    Some((
        name,
        map,
        *numbers.get(2)? as u32,
        *numbers.get(3)? as u32,
        ping,
    ))
}

#[cfg(test)]
fn a2s_once(ip: &str, port: u16) -> Option<Info> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.set_read_timeout(Some(Duration::from_millis(1200)))
        .ok()?;
    sock.connect((ip.parse::<std::net::Ipv4Addr>().ok()?, port))
        .ok()?;
    let t0 = Instant::now();
    sock.send(INFO_REQUEST).ok()?;
    let mut buf = [0u8; 1400];
    let mut n = sock.recv(&mut buf).ok()?;
    if n == 9 && buf.starts_with(b"\xff\xff\xff\xffA") {
        let mut request = INFO_REQUEST.to_vec();
        request.extend_from_slice(&buf[5..9]);
        sock.send(&request).ok()?;
        n = sock.recv(&mut buf).ok()?;
    }
    parse_info(&buf[..n], t0.elapsed().as_millis() as u32)
}

fn ping_color(ping: u32) -> egui::Color32 {
    match ping {
        0..=100 => egui::Color32::from_rgb(0x00, 0xFF, 0xAA),
        101..=200 => egui::Color32::from_rgb(0xD9, 0xD9, 0x26),
        _ => RED,
    }
}

pub(super) use super::browser::{Browser, ServerList};
use super::{widgets::*, *};
pub fn tabs(ui: &egui::Ui, app: &mut LauncherApp) {
    let mut x = 236.;
    let scale = ((ui.max_rect().width() - 236.) / 749.).min(1.);
    for (list, label, width) in ServerList::ALL {
        let width = width * scale;
        if tab(ui, x, width, label, app.tab == list) && app.tab != list {
            app.search.clear();
            app.browser.criteria = Default::default();
            app.browser.flags = Default::default();
            app.browser.choices = Default::default();
            list.refresh(app);
        }
        x += width + 1.;
    }
}
fn panel(ui: &egui::Ui, r: Rect, color: Color32) {
    ui.painter().rect_filled(r, 0., color);
}
#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut egui::Ui,
    s: &mut ServerRow,
    i: usize,
    app_selected: &mut Option<usize>,
    open: &mut bool,
    icons: &Icons,
    friends: &super::friends::FriendsRadar,
    intel: &mut super::intel::ServerIntel,
    watcher: &super::watcher::SlotWatcher,
    watch_auto_join: &mut bool,
    watch_action: &mut Option<(ServerRow, bool)>,
    note_changed: &mut bool,
    card_cache: &mut rustc_hash::FxHashMap<(String, u32), Option<super::review::ServerCard>>,
    open_url: &mut Option<String>,
    probe_result: Option<&super::telemetry::PingProbeResult>,
    probing: bool,
    probe_request: &mut Option<ServerRow>,
    in_compare: bool,
    compare_toggle: &mut Option<ServerRow>,
    row_h: f32,
    buf: &mut String,
) -> (bool, bool) {
    use std::fmt::Write;
    let compact = row_h < 36.;
    let ico_sz = if compact { 15. } else { 18. };
    let font_sz = if compact { 13. } else { 14. };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
    let c = r.center().y;
    let end = r.right();
    let selected = *app_selected == Some(i);
    let res = hit(ui, rect(279., r.top(), end - 455., row_h), ("row", i));
    let arrow = hit(ui, rect(end - 64., r.top(), 56., row_h), ("arrow", i));
    let hovered = ui.rect_contains_pointer(r);
    if selected {
        panel(ui, r, Color32::from_gray(51));
    } else {
        shade(ui, rect(r.left(), r.top(), r.width(), row_h - 1.), 152);
    }
    let star = rect(247., c - ico_sz * 0.5, ico_sz, ico_sz);
    if s.fav {
        draw_icon(ui, icons.favorite.as_ref(), star, WHITE);
    } else {
        draw_icon(ui, icons.empty_star.as_ref(), star, Color32::from_gray(78));
    }
    let toggled = hit(ui, star.expand(5.), ("star", i)).clicked();
    if toggled {
        s.fav = !s.fav;
    }
    let tint = |yes| if yes { WHITE } else { Color32::from_gray(63) };
    let (is_mod, is_be, valid_name, day_opt) = if s.indexed {
        (
            s.index.has(browser::FLAG_MODDED),
            s.index.has(browser::FLAG_BATTLEYE),
            s.index.has(browser::FLAG_VALID_NAME),
            s.index.day(),
        )
    } else {
        (
            s.tags.split(',').any(|tag| tag == "mod"),
            s.tags.contains("battleye"),
            s.display_name().is_some(),
            s.day(),
        )
    };
    draw_icon(ui, icons.lock.as_ref(), rect(280., c - ico_sz * 0.5 + 1., ico_sz, ico_sz), tint(s.locked));
    draw_icon(ui, icons.modded.as_ref(), rect(311., c - ico_sz * 0.5 + 1., ico_sz, ico_sz), tint(is_mod));
    draw_icon(ui, icons.be.as_ref(), rect(341., c - ico_sz * 0.5 + 1., ico_sz, ico_sz), tint(is_be));
    let status = if valid_name {
        Color32::from_rgb(0, 255, 170)
    } else {
        MUTED
    };
    ui.painter()
        .circle_filled(pos2(385., c), if compact { 6.5 } else { 8. }, status);
    let label = s.display_name().unwrap_or("Server name unavailable");
    if res.hovered() {
        res.clone().on_hover_text(label);
    }
    let name_max_w = (end - 941.).max(40.);
    let friend_names = friends.friends_for(s);
    let mut name_clip_w = name_max_w;
    if !friend_names.is_empty() {
        let badge_text = if friend_names.len() == 1 {
            let one = &friend_names[0];
            if one.chars().count() > 14 {
                format!("{}…", one.chars().take(13).collect::<String>())
            } else {
                one.clone()
            }
        } else {
            format!("{} friends", friend_names.len())
        };
        let badge_w = (badge_text.chars().count() as f32 * 7.2 + 16.).clamp(48., 124.);
        let pill_h = if compact { 18. } else { 20. };
        if name_max_w > badge_w + 48. {
            let pill = rect(402. + name_max_w - badge_w, c - pill_h * 0.5, badge_w, pill_h);
            ui.painter()
                .rect_filled(pill, 4., Color32::from_rgb(0x11, 0x3A, 0x29));
            ui.painter().rect_stroke(
                pill.shrink(0.5),
                4.,
                Stroke::new(1.0_f32, Color32::from_rgb(0x00, 0xD0, 0x84)),
            );
            ui.painter().display_text(
                pill.center() - vec2(0., 0.5),
                Align2::CENTER_CENTER,
                &badge_text,
                FontId::proportional(if compact { 11. } else { 11.5 }),
                Color32::from_rgb(0x88, 0xFF, 0xCC),
            );
            let tip = format!("Playing now: {}", friend_names.join(", "));
            ui.interact(pill, ui.id().with(("friend-pill", i)), Sense::hover())
                .on_hover_text(tip);
            name_clip_w = name_max_w - badge_w - 8.;
        }
    }
    ui.painter()
        .with_clip_rect(rect(402., r.top(), name_clip_w, row_h))
        .display_text(
            pos2(406., c - 1.),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(font_sz),
            TEXT,
        );
    let center = |x: f32, label: &str, color| {
        ui.painter().display_text(
            pos2(end - x, c - 1.),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(font_sz),
            color,
        );
    };
    center(465., &s.map, TEXT);
    if let Some(day) = day_opt {
        let time = rect(end - 376., c - ico_sz * 0.5, ico_sz, ico_sz);
        if day {
            draw_icon(ui, icons.day.as_ref(), time, TEXT);
        } else {
            draw_icon(ui, icons.night.as_ref(), time, TEXT);
        }
        if let Some(sun) = super::telemetry::sun_countdown(&s.tags) {
            ui.interact(time, ui.id().with(("sun-tip", i)), Sense::hover())
                .on_hover_text(sun.tooltip());
        }
    }
    buf.clear();
    match s.players {
        Some(v) => {
            let _ = write!(buf, "{v}");
        }
        None => buf.push('–'),
    }
    buf.push_str(" / ");
    match s.max_players {
        Some(v) => {
            let _ = write!(buf, "{v}");
        }
        None => buf.push('–'),
    }
    center(288., buf, TEXT);
    if let Some(ping) = s.ping_ms {
        buf.clear();
        let _ = write!(buf, "{ping} ms");
        center(210., buf, ping_color(ping));
    }
    chevron(ui, pos2(end - 31., c), selected, TEXT);
    if res.clicked() || arrow.clicked() {
        *app_selected = if selected { None } else { Some(i) };
    }
    let join_h = if compact { 22. } else { 28. };
    let join = hovered && button(ui, rect(end - 170., c - join_h * 0.5, 117., join_h), "JOIN", true);
    if selected {
        let (detail, _) = ui.allocate_exact_size(vec2(r.width(), 316.), Sense::hover());
        panel(
            ui,
            rect(
                detail.left(),
                detail.top(),
                detail.width(),
                detail.height() - 1.,
            ),
            Color32::from_gray(51),
        );
        let intel_box = rect(700., detail.top() + 20., (end - 705.).max(220.), 286.);
        panel(ui, intel_box, Color32::from_gray(26));
        border(ui, intel_box, LINE);
        draw_intel_card(
            ui,
            s,
            i,
            intel_box,
            friend_names,
            intel,
            watcher,
            watch_auto_join,
            watch_action,
            note_changed,
            probe_result,
            probing,
            probe_request,
        );
        let cmp_r = rect(247., detail.top() + 54., 112., 26.);
        let cmp_resp = hit(ui, cmp_r, ("compare-toggle", i));
        ui.painter().rect_filled(
            cmp_r,
            0.,
            if in_compare {
                Color32::from_rgb(0x11, 0x3A, 0x29)
            } else if cmp_resp.hovered() {
                Color32::from_gray(42)
            } else {
                Color32::from_gray(24)
            },
        );
        border(
            ui,
            cmp_r,
            if in_compare {
                Color32::from_rgb(0x00, 0xD0, 0x84)
            } else {
                LINE
            },
        );
        ui.painter().display_text(
            cmp_r.center() - vec2(0., 0.5),
            Align2::CENTER_CENTER,
            if in_compare { "In Compare ✓" } else { "Compare" },
            FontId::proportional(12.5),
            if in_compare {
                Color32::from_rgb(0x88, 0xFF, 0xCC)
            } else {
                TEXT
            },
        );
        if cmp_resp
            .on_hover_text("Pin up to 2 servers to compare mods, ping, and playtime side by side")
            .clicked()
        {
            *compare_toggle = Some(s.clone());
        }
        let cached_card = card_cache
            .entry((s.ip.clone(), s.port))
            .or_insert_with(|| super::review::cached_card(s))
            .clone();
        if let Some(card) = cached_card {
            let pill = rect(247., detail.top() + 20., 112., 26.);
            let resp = hit(ui, pill, ("owner-card-pill", i));
            ui.painter().rect_filled(
                pill,
                0.,
                if resp.hovered() {
                    Color32::from_rgb(0x19, 0x52, 0x3A)
                } else {
                    Color32::from_rgb(0x11, 0x3A, 0x29)
                },
            );
            border(ui, pill, Color32::from_rgb(0x00, 0xD0, 0x84));
            ui.painter().display_text(
                pill.center() - vec2(0., 0.5),
                Align2::CENTER_CENTER,
                "Owner Info ↗",
                FontId::proportional(12.5),
                Color32::from_rgb(0x88, 0xFF, 0xCC),
            );
            let mut tip_lines = Vec::new();
            if let Some(tag) = &card.tagline {
                tip_lines.push(tag.clone());
            }
            if let Some(ws) = &card.wipe_schedule {
                tip_lines.push(format!("Wipe: {ws}"));
            }
            if let Some(nw) = &card.next_wipe {
                tip_lines.push(format!("Next wipe: {nw}"));
            }
            for rule in card.rules.iter().take(3) {
                tip_lines.push(format!("• {rule}"));
            }
            let clicked = if tip_lines.is_empty() {
                resp.clicked()
            } else {
                resp.on_hover_text(tip_lines.join("\n")).clicked()
            };
            if clicked {
                if let Some(u) = card.discord.or(card.website) {
                    *open_url = Some(u);
                } else {
                    *open = true;
                }
            }
        }
        let y = detail.top() + 32.;
        text(ui, 416., y, "Mods:", 14., MUTED);
        text(
            ui,
            466.,
            y,
            if s.tags.split(',').any(|tag| tag == "mod") {
                "Modded"
            } else {
                "Unknown"
            },
            14.,
            accent_link(),
        );
        if button(ui, rect(568., y - 13., 112., 27.), "More details...", false) {
            *open = true;
        }
        details(ui, s, 456., y + 40., false);
    }
    (toggled, join || res.double_clicked())
}
#[allow(clippy::too_many_arguments)]
fn draw_intel_card(
    ui: &mut egui::Ui,
    s: &ServerRow,
    i: usize,
    box_r: Rect,
    friend_names: &[String],
    intel: &mut super::intel::ServerIntel,
    watcher: &super::watcher::SlotWatcher,
    watch_auto_join: &mut bool,
    watch_action: &mut Option<(ServerRow, bool)>,
    note_changed: &mut bool,
    probe_result: Option<&super::telemetry::PingProbeResult>,
    probing: bool,
    probe_request: &mut Option<ServerRow>,
) {
    let bx = box_r.left();
    let by = box_r.top();
    let bw = box_r.width();
    let key = super::intel::key_for(s);
    let samples = key.map(|k| intel.history(k)).unwrap_or(&[]);

    text(ui, bx + 10., by + 14., "Population History", 13., accent_link());
    let stats_text = if !samples.is_empty() {
        let peak = samples.iter().map(|p| p.players).max().unwrap_or(0);
        let cap = samples.last().map(|p| p.max_players).unwrap_or(0);
        format!("Peak {peak}/{cap} · {} samples", samples.len())
    } else {
        "No history yet".to_owned()
    };
    ui.painter().display_text(
        pos2(bx + bw - 10., by + 14.),
        Align2::RIGHT_CENTER,
        &stats_text,
        FontId::proportional(11.5),
        MUTED,
    );

    let chart = rect(bx + 10., by + 28., bw - 20., 68.);
    ui.painter().rect_filled(chart, 0., Color32::from_gray(16));
    border(ui, chart, LINE);
    let mid_y = chart.center().y;
    if !samples.is_empty() {
        ui.painter().hline(
            chart.x_range(),
            mid_y,
            Stroke::new(1.0_f32, Color32::from_gray(38)),
        );
    }
    if samples.len() >= 2 {
        let max_cap = samples
            .iter()
            .map(|p| p.max_players)
            .max()
            .unwrap_or(1)
            .max(1) as f32;
        let inner = chart.shrink2(vec2(6., 8.));
        let n = samples.len();
        let pt = |idx: usize| {
            let t = idx as f32 / (n - 1) as f32;
            let frac = (samples[idx].players as f32 / max_cap).clamp(0., 1.);
            pos2(
                inner.left() + t * inner.width(),
                inner.bottom() - frac * inner.height(),
            )
        };
        let pts: Vec<egui::Pos2> = (0..n).map(pt).collect();
        let mut fill_pts = Vec::with_capacity(pts.len() + 2);
        fill_pts.push(pos2(inner.left(), chart.bottom() - 1.));
        fill_pts.extend_from_slice(&pts);
        fill_pts.push(pos2(inner.right(), chart.bottom() - 1.));
        let ac = accent();
        ui.painter().add(egui::Shape::convex_polygon(
            fill_pts,
            Color32::from_rgba_unmultiplied(ac.r(), ac.g(), ac.b(), 48),
            Stroke::NONE,
        ));
        ui.painter()
            .add(egui::Shape::line(pts.clone(), Stroke::new(1.8_f32, accent_hover())));
        if let Some(&last) = pts.last() {
            ui.painter().circle_filled(last, 3.0, WHITE);
            ui.painter()
                .circle_stroke(last, 3.0, Stroke::new(1.4_f32, accent_hover()));
        }
        let resp = ui.interact(chart, ui.id().with(("spark", i)), Sense::hover());
        if resp.hovered() {
            if let Some(pos) = ui.ctx().pointer_hover_pos() {
                let frac = ((pos.x - inner.left()) / inner.width().max(1.)).clamp(0., 1.);
                let idx = (frac * (n - 1) as f32).round() as usize;
                let sample = samples[idx];
                let sp = pts[idx];
                ui.painter().vline(
                    sp.x,
                    chart.y_range(),
                    Stroke::new(1.0_f32, Color32::from_gray(110)),
                );
                ui.painter().circle_filled(sp, 3.5, WHITE);
                let age_mins = super::intel::now_unix_mins().saturating_sub(sample.unix_mins);
                let age = if age_mins < 60 {
                    format!("{age_mins}m ago")
                } else if age_mins < 1440 {
                    format!("{}h ago", age_mins / 60)
                } else {
                    format!("{}d ago", age_mins / 1440)
                };
                resp.on_hover_text(format!(
                    "{age} · {} / {} players",
                    sample.players, sample.max_players
                ));
            }
        }
    } else if samples.len() == 1 {
        let s0 = samples[0];
        let frac = (s0.players as f32 / s0.max_players.max(1) as f32).clamp(0., 1.);
        let cy = chart.bottom() - 8. - frac * (chart.height() - 16.);
        let p = pos2(chart.center().x, cy);
        ui.painter().circle_filled(p, 3.5, WHITE);
        ui.painter()
            .circle_stroke(p, 3.5, Stroke::new(1.5_f32, accent_hover()));
        ui.painter().display_text(
            pos2(chart.center().x, chart.bottom() - 14.),
            Align2::CENTER_CENTER,
            format!("1 sample recorded ({}/{})", s0.players, s0.max_players),
            FontId::proportional(11.5),
            MUTED,
        );
    } else {
        ui.painter().display_text(
            chart.center(),
            Align2::CENTER_CENTER,
            "Populates automatically as you refresh servers",
            FontId::proportional(12.),
            MUTED,
        );
    }

    text(ui, bx + 10., by + 109., "Personal Note", 13., TEXT);
    if !friend_names.is_empty() {
        let fline = format!("Friends: {}", friend_names.join(", "));
        ui.painter()
            .with_clip_rect(rect(bx + 108., by + 98., (bw - 118.).max(20.), 22.))
            .display_text(
                pos2(bx + bw - 10., by + 109.),
                Align2::RIGHT_CENTER,
                &fline,
                FontId::proportional(12.),
                Color32::from_rgb(0x88, 0xFF, 0xCC),
            );
    }
    let mut note_buf = key.map(|k| intel.note(k).to_owned()).unwrap_or_default();
    let note_resp = input(
        ui,
        rect(bx + 10., by + 123., bw - 20., 28.),
        &mut note_buf,
        "Add a private note (wipe day, base grid, rules…)",
        ("server-note", i),
    );
    if note_resp.changed() {
        if let Some(k) = key {
            intel.set_note(k, note_buf);
            *note_changed = true;
        }
    }

    let mut col_buf = key.map(|k| intel.collection(k).to_owned()).unwrap_or_default();
    if input(
        ui,
        rect(bx + 10., by + 157., 136., 26.),
        &mut col_buf,
        "Collection…",
        ("server-col", i),
    )
    .changed()
    {
        if let Some(k) = key {
            intel.set_collection(k, col_buf);
            *note_changed = true;
        }
    }
    let mut wipe_buf = key.map(|k| intel.wipe(k).to_owned()).unwrap_or_default();
    if input(
        ui,
        rect(bx + 152., by + 157., 156., 26.),
        &mut wipe_buf,
        "Wipe YYYY-MM-DD",
        ("server-wipe", i),
    )
    .changed()
    {
        if let Some(k) = key {
            intel.set_wipe(k, wipe_buf);
            *note_changed = true;
        }
    }
    if bw >= 360. {
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut badges = Vec::new();
        if let Some(st) = key.and_then(|k| intel.stats(k)) {
            badges.push(format!(
                "Played {} ({})",
                super::intel::format_playtime(st.total_secs),
                st.sessions
            ));
        }
        if let Some(k) = key {
            let wb = super::intel::format_wipe_badge(intel.wipe(k), now_unix);
            if !wb.is_empty() {
                badges.push(wb);
            }
        }
        if !badges.is_empty() {
            ui.painter()
                .with_clip_rect(rect(bx + 314., by + 157., (bw - 324.).max(20.), 26.))
                .display_text(
                    pos2(bx + bw - 10., by + 170.),
                    Align2::RIGHT_CENTER,
                    badges.join(" · "),
                    FontId::proportional(11.5),
                    Color32::from_rgb(0x88, 0xFF, 0xCC),
                );
        }
    }

    let watching_this = watcher.is_watching(s);
    let btn_label = if watching_this {
        "Stop watching"
    } else {
        "Watch for open slot"
    };
    if button(ui, rect(bx + 10., by + 193., 154., 28.), btn_label, watching_this) {
        *watch_action = Some((s.clone(), !watching_this));
    }
    let mut auto = if watching_this {
        watcher.target.as_ref().is_some_and(|t| t.auto_join)
    } else {
        *watch_auto_join
    };
    let toggle_auto = if bw >= 355. {
        check(
            ui,
            bx + 174.,
            by + 207.,
            "Auto-Join when open",
            &mut auto,
            ("watch-auto", i),
        )
    } else {
        check(
            ui,
            bx + 10.,
            by + 230.,
            "Auto-Join when open",
            &mut auto,
            ("watch-auto", i),
        )
    };
    if toggle_auto {
        *watch_auto_join = auto;
    }
    if bw >= 355. {
        let status_line = if watching_this {
            match watcher.target.as_ref().map(|t| &t.state) {
                Some(super::watcher::WatchState::SlotOpened {
                    players,
                    max_players,
                }) => (
                    format!("Slot open! {players} / {max_players}"),
                    Color32::from_rgb(0x00, 0xFF, 0xAA),
                ),
                _ => {
                    let t = watcher.target.as_ref().unwrap();
                    let counts = match t.last_players {
                        Some((p, m)) => format!("{p} / {m}"),
                        None => "checking…".to_owned(),
                    };
                    let ago = t
                        .last_reply
                        .or(t.last_probe)
                        .map(|inst| format!(" · checked {}s ago", inst.elapsed().as_secs()))
                        .unwrap_or_default();
                    (format!("Watching: {counts}{ago}"), TEXT)
                }
            }
        } else {
            (
                "Opt-in · polls this server every 3s · chime + taskbar flash".to_owned(),
                MUTED,
            )
        };
        text(ui, bx + 10., by + 231., status_line.0, 12., status_line.1);
    }
    let probe_btn_label = if probing { "Probing…" } else { "Ping test" };
    if button(
        ui,
        rect(bx + 10., by + 249., 96., 26.),
        probe_btn_label,
        probing,
    ) && !probing
    {
        *probe_request = Some(s.clone());
    }
    let (probe_txt, probe_col) = if probing {
        ("Running 5-packet A2S probe…".to_owned(), MUTED)
    } else if let Some(res) = probe_result {
        let col = match res.grade() {
            super::telemetry::StabilityGrade::Stable => Color32::from_rgb(0x00, 0xE0, 0x90),
            super::telemetry::StabilityGrade::Moderate => Color32::from_rgb(0xE0, 0xA8, 0x2E),
            super::telemetry::StabilityGrade::Unstable
            | super::telemetry::StabilityGrade::Unreachable => RED_HOVER,
        };
        (res.summary(), col)
    } else {
        ("5-packet A2S ping, jitter & loss test".to_owned(), MUTED)
    };
    let bars_w = if probe_result.is_some() && bw >= 420. {
        50.
    } else {
        0.
    };
    ui.painter()
        .with_clip_rect(rect(
            bx + 114.,
            by + 249.,
            (bw - 124. - bars_w).max(40.),
            26.,
        ))
        .display_text(
            pos2(bx + 116., by + 262.),
            Align2::LEFT_CENTER,
            &probe_txt,
            FontId::proportional(11.5),
            probe_col,
        );
    if let Some(res) = probe_result.filter(|_| bw >= 420.) {
        let max_rtt = res.max_ms.max(100) as f32;
        let base_x = bx + bw - 10. - (5. * 8. - 2.);
        let base_y = by + 271.;
        for (bi, sample) in res.samples_ms.iter().take(5).enumerate() {
            let x0 = base_x + bi as f32 * 8.;
            match sample {
                Some(ms) => {
                    let h = ((*ms as f32 / max_rtt) * 18.).clamp(4., 18.);
                    ui.painter().rect_filled(
                        rect(x0, base_y - h, 6., h),
                        0.,
                        ping_color(*ms),
                    );
                }
                None => {
                    ui.painter()
                        .rect_filled(rect(x0, base_y - 3., 6., 3.), 0., RED);
                }
            }
        }
    }
}
fn details(ui: &egui::Ui, s: &ServerRow, x: f32, y: f32, full: bool) {
    let tag = |k: &str| {
        s.tags
            .split(',')
            .find_map(|v| v.strip_prefix(k))
            .and_then(|v| v.parse::<f32>().ok())
            .map_or("–".into(), |v| format!("{v}x"))
    };
    let mut fields = vec![];
    if full {
        fields.push((
            "BattlEye protected:",
            if s.tags.contains("battleye") {
                "Protected"
            } else {
                "Unknown"
            }
            .to_owned(),
        ));
        fields.push((
            "Password required:",
            if s.locked {
                "Protected by password"
            } else {
                "No"
            }
            .to_owned(),
        ));
        fields.push(("Map:", s.map.clone()));
    }
    fields.extend([
        (
            "Server Type:",
            if s.tags.contains("privHive") {
                "Private"
            } else {
                "–"
            }
            .into(),
        ),
        (
            "Mode:",
            if s.tags.contains("no3rd") {
                "1st Person"
            } else if !s.tags.is_empty() {
                "3rd & 1st Person"
            } else {
                "–"
            }
            .into(),
        ),
        (
            "DLCs:",
            s.required_dlc().map_or("–", |(_, name)| name).into(),
        ),
    ]);
    if let Some(sun) = super::telemetry::sun_countdown(&s.tags) {
        fields.push(("In-Game Time:", sun.short_label()));
    }
    fields.extend([
        ("Day Acceleration:", tag("etm")),
        ("Night Acceleration:", tag("entm")),
        ("IP Address:", format!("{} : {}", s.ip, s.port)),
    ]);
    if !full {
        let required = s
            .version
            .parse::<u32>()
            .ok()
            .filter(|v| *v >= 100)
            .map(|v| if v >= 100_000_000 { v / 1_000_000 } else { v })
            .map(|v| format!("{}.{:02}", v / 100, v % 100))
            .unwrap_or_else(|| s.version.split('.').take(2).collect::<Vec<_>>().join("."));
        fields.push((
            "Required Version:",
            if required.is_empty() {
                required
            } else {
                format!("{required}.*")
            },
        ));
    }
    for (i, (key, value)) in fields.iter().enumerate() {
        let step = if full && ui.ctx().screen_rect().height() < 763. {
            23.
        } else {
            27.
        };
        let cy = y + step * i as f32
            - if full && i <= 1 {
                if i == 0 {
                    6.
                } else {
                    2.
                }
            } else {
                0.
            };
        ui.painter().display_text(
            pos2(x, cy),
            Align2::RIGHT_CENTER,
            key,
            FontId::proportional(14.),
            MUTED,
        );
        let image = match *key {
            "BattlEye protected:" if s.tags.contains("battleye") => Some((
                "be",
                crate::gui::art::get("serverbrowser_battleye.png"),
            )),
            "Password required:" if s.locked => Some((
                "lock",
                crate::gui::art::get("password.png"),
            )),
            "Mode:" if !s.tags.is_empty() => Some((
                "perspective",
                crate::gui::art::get("diff-3pv.png"),
            )),
            _ => None,
        };
        if let Some((name, bytes)) = image {
            icon(ui, name, bytes, rect(x + 10., cy - 8., 16., 16.), WHITE);
        }
        text(
            ui,
            x + if image.is_some() { 34. } else { 10. },
            cy,
            value,
            14.,
            WHITE,
        );
    }
}
fn direct_address(host: &str, port: &str) -> Option<(String, u16, Option<u16>)> {
    let (host, query) = match host.trim().split_once('/') {
        Some((host, q)) => (host, Some(q.parse::<std::num::NonZeroU16>().ok()?.get())),
        None => (host, None),
    };
    let (ip, port) = address(host, port)?;
    Some((ip, port, query))
}
fn address(host: &str, port: &str) -> Option<(String, u16)> {
    let (host, port) = host
        .trim()
        .split_once(':')
        .unwrap_or((host.trim(), port.trim()));
    let port = if port.is_empty() {
        2302
    } else {
        port.parse::<std::num::NonZeroU16>().ok()?.get()
    };
    let ip = host.parse::<std::net::Ipv4Addr>().ok()?;
    if ip.is_multicast() || ip.is_unspecified() || ip.is_broadcast() {
        return None;
    }
    Some((ip.to_string(), port))
}
pub(super) fn connect(app: &mut LauncherApp, row: ServerRow) {
    connect_with_setup(app, row, None)
}
pub(super) fn connect_with_setup(app: &mut LauncherApp, row: ServerRow, setup: Option<Vec<u64>>) {
    if app.running {
        app.fail("DayZ is already running.");
        return;
    }
    let Ok(port) = u16::try_from(row.port) else {
        app.fail("Invalid server port.");
        return;
    };
    if address(&row.ip, &row.port.to_string()).is_none() {
        app.fail("Invalid server address.");
        return;
    }
    let reviewed = app.browser.mods;
    app.direct_open = false;
    app.browser.mods = false;
    app.session.last_host = row.ip.clone();
    app.session.last_port = port.to_string();
    let snapshot = if reviewed {
        app.review
            .result
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .cloned()
    } else {
        None
    };
    let order = setup.as_ref().and(snapshot.as_ref());
    if setup.is_some() && order.is_none() {
        app.fail("Server requirements changed. Retry Join.");
        return;
    }
    app.launch_to(
        order.is_none_or(|req| !req.items.is_empty()),
        Some((&row.ip, port)),
        setup.unwrap_or_default(),
        order,
    );
    if app.running {
        app.pending_join = Some((row, snapshot));
    }
}
fn modal(ctx: &egui::Context, id: &str, body: impl FnOnce(&mut egui::Ui, Rect)) {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new(id))
        .fixed_pos(screen.min)
        .movable(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            shade(ui, r, 172);
            body(ui, r);
        });
}
fn direct(ctx: &egui::Context, app: &mut LauncherApp) {
    modal(ctx, "direct", |ui, screen| {
        let r = Rect::from_center_size(screen.center(), vec2(402., 202.));
        let x = r.left();
        let y = r.top();
        panel(ui, r, Color32::from_gray(17));
        border(ui, r, LINE);
        text(ui, x + 8., y + 19., "Direct connect", 16., WHITE);
        for direction in [-1., 1.] {
            let c = pos2(x + 382., y + 19.);
            ui.painter().line_segment(
                [c + vec2(-6., -5. * direction), c + vec2(6., 5. * direction)],
                Stroke::new(2.5_f32, WHITE),
            );
        }
        for (i, label) in ["IP Address:", "Port:", "Add to favorites:"]
            .iter()
            .enumerate()
        {
            text(ui, x + 8., y + 51. + 33. * i as f32, label, 14., TEXT);
        }
        let addr = input(
            ui,
            rect(x + 122., y + 36., 280., 30.),
            &mut app.server_ip,
            "IPv4 or IP:game port/query port",
            "ip",
        );
        if addr.has_focus() {
            border(ui, rect(x + 122., y + 36., 280., 30.), RED);
        }
        if app.browser.focus_ip {
            addr.request_focus();
            app.browser.focus_ip = false;
        }
        input(
            ui,
            rect(x + 122., y + 71., 80., 27.),
            &mut app.server_port,
            "2302",
            "port",
        );
        check(
            ui,
            x + 119.,
            y + 119.,
            "",
            &mut app.browser.add_fav,
            "favorite",
        );
        if app.browser.invalid_address {
            text(
                ui,
                x + 10.,
                y + 167.,
                "Enter a valid IPv4 and port",
                14.,
                RED_HOVER,
            );
        }
        if button(ui, rect(x + 201., y + 151., 95., 35.), "Connect", true)
            || ui.input(|i| i.key_pressed(egui::Key::Enter))
        {
            if let Some((ip, port, query)) = direct_address(&app.server_ip, &app.server_port) {
                app.review.password.clear();
                let mut row = app.direct_row(ip, port);
                if let Some(query) = query {
                    row.query = format!("{}:{query}", row.ip);
                }
                if app.browser.add_fav
                    && !app
                        .browser
                        .favorites
                        .iter()
                        .any(|s| s.ip == row.ip && s.port == row.port)
                {
                    row.fav = true;
                    app.browser.favorites.push(row.clone());
                    app.save_session();
                    if app.tab == ServerList::Favorites {
                        app.servers = app.browser.favorites.clone();
                    }
                }
                app.begin_join(row);
            } else {
                app.browser.invalid_address = true
            }
        }
        if button(ui, rect(x + 306., y + 151., 85., 35.), "Cancel", false)
            || hit(ui, rect(x + 360., y, 42., 35.), "close").clicked()
            || ui.input(|i| i.key_pressed(egui::Key::Escape))
        {
            app.direct_open = false;
        }
    });
}
fn server_mods(ctx: &egui::Context, app: &mut LauncherApp) {
    let Some(s) = app
        .review
        .row
        .clone()
        .or_else(|| app.selected.and_then(|i| app.servers.get(i)).cloned())
    else {
        app.browser.mods = false;
        return;
    };
    if app.review.target.is_none() {
        app.query_requirements(&s);
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape))
        && app.review.editing_source.is_none()
        && app.review.discovery.is_none()
    {
        app.browser.mods = false;
        return;
    }
    let data = app.review.result.clone();
    let loading = data.is_none() && !app.offline();
    if loading {
        ctx.request_repaint_after(std::time::Duration::from_millis(25));
    }
    let req = data.as_ref().and_then(|v| v.as_ref().ok());
    let ready = req.is_some_and(|r| r.ready());
    let count = req.map_or(0, |r| r.items.len());
    use review::ListStatus;
    let status = req.map(|r| r.status);
    let warning = matches!(
        status,
        Some(
            ListStatus::TailCut
                | ListStatus::Advertised
                | ListStatus::Recovered { .. }
                | ListStatus::Suggested { .. }
        )
    );
    let mut source_message = match status {
        Some(ListStatus::Manifest { advertised }) => Some(format!(
            "Owner manifest · {count} mods, {} added to the server reply.",
            count - advertised
        )),
        Some(ListStatus::Recovered { advertised }) => Some(format!(
            "Recovered {} of {count} mods from verified history. Check the order before joining.",
            count - advertised
        )),
        Some(ListStatus::Suggested { source, .. }) => Some(if req.is_some_and(|r| r.overflow) {
            format!("{count} mods · {source}. Server overflow. Review for omissions.")
        } else {
            format!("{count} mods with IDs suggested by {source}. Review before joining.")
        }),
        Some(ListStatus::Confirmed) => {
            Some(format!("{count} mods match your last confirmed join."))
        }
        Some(ListStatus::TailCut) => Some(format!(
            "Received all {count} mod records. The reply ended early. Review the list."
        )),
        Some(ListStatus::HistoryOnly) => Some(format!(
            "Server unavailable. Showing {count} previously verified mods for reference."
        )),
        Some(ListStatus::ManifestUnavailable) => {
            Some("Manifest unavailable or expired. Retry or update the manifest URL.".to_string())
        }
        Some(ListStatus::ManifestConflict) => {
            Some("The manifest conflicts with the server list. Check the manifest URL.".to_string())
        }
        Some(ListStatus::Advertised) => Some(format!(
            "Received all {count} listed mods directly. The server flagged possible omissions."
        )),
        Some(ListStatus::SteamUnavailable { first, count: bad }) => req.map(|r| {
            let item = &r.items[first];
            let name: String = item.name.chars().take(27).collect();
            format!(
                "{count} IDs found. Steam could not verify {bad}. Check #{} {name} ({})",
                first + 1,
                item.id.unwrap_or_default()
            )
        }),
        Some(ListStatus::Incomplete) => req.map(|r| {
            let known = r.items.iter().filter(|m| m.id.is_some()).count();
            if let Some(pos) = r.items.iter().position(|m| m.id.is_none()) {
                format!(
                    "{known} of {} IDs available. Check mod #{} or import a complete list.",
                    r.minimum.unwrap_or(count),
                    pos + 1
                )
            } else {
                format!("Received {known} mods. Retry or supply the owner's complete list.")
            }
        }),
        _ => None,
    };
    let missing = req.map_or_else(Default::default, |r| app.missing(r));
    let downloading = missing.iter().any(|id| app.steam.busy(*id));
    let store = s.required_dlc().filter(|(id, _)| {
        app.steam
            .client
            .as_ref()
            .is_some_and(|c| !c.apps().is_subscribed_app(steamworks::AppId(*id)))
    });
    use review::join::Decision;
    let mut blocked = false;
    let subscriptions = app.review.pending_subscriptions.len();
    let confirm_note = if subscriptions == 1 {
        "Subscribe to one Steam Workshop item, verify the files and join.".to_owned()
    } else {
        format!("Subscribe to {subscriptions} Steam Workshop items, verify the files and join.")
    };

    if let Some(Err(error)) = &data {
        source_message = Some(format!(
            "Server check failed. {}",
            error.chars().take(85).collect::<String>()
        ));
    }
    if let Some(req) = req {
        let automatic = std::mem::take(&mut app.review.automatic);
        let needs_consent = subscriptions > 0;
        let decision = review::join::decide(
            &s,
            req,
            &app.game_version,
            app.use_be,
            store.is_none(),
            needs_consent,
            app.views.auto_subscribe && !app.safe_mode,
        );
        match decision {
            Decision::Block(reason) => {
                source_message = Some(reason.to_owned());
                blocked = true;
            }
            Decision::Launch
                if automatic && !app.running && !app.offline() && !app.review.imported =>
            {
                app.review_action(&s, true);
                return;
            }
            _ => {}
        }
        if !blocked && ready && s.locked && app.review.password.is_empty() {
            source_message = Some("Enter the server password to continue.".to_owned());
        }
    }
    modal(ctx, "server-mods", |ui, screen| {
        let r = screen.shrink2(vec2(((screen.width() - 960.) / 2.).max(12.), 20.));
        let x = r.left();
        let y = r.top();
        let w = r.width();
        panel(ui, r, Color32::from_gray(17));
        border(ui, r, LINE);
        text(
            ui,
            x + 7.,
            y + 19.,
            s.display_name().unwrap_or("Server name unavailable"),
            16.,
            WHITE,
        );
        panel(
            ui,
            rect(x, y + 37., w, 35.),
            if (ready && !warning && !blocked) || loading {
                LINE
            } else if warning {
                Color32::from_rgb(108, 62, 9)
            } else {
                Color32::from_rgb(128, 0, 0)
            },
        );
        text(
            ui,
            x + 6.,
            y + 54.,
            if let Some(error) = &app.review.source_error {
                error
            } else if app.review.editing_source.is_some() {
                "Use a trusted HTTPS manifest from this server’s owner."
            } else if loading {
                "Retrieving server requirements…"
            } else if let Some(message) = &source_message {
                message
            } else if req.is_some_and(|r| r.verified) {
                "Official server signature verified"
            } else if app.review.imported {
                "Imported list · confirm the server owner's load order"
            } else if ready {
                "Server requirements received"
            } else if data.is_some() {
                "Server did not return a usable mod list. Retry or import a complete list."
            } else {
                "Server mod data is unavailable, list of required mods might be incomplete"
            },
            14.,
            WHITE,
        );
        if s.locked {
            text(ui, r.right() - 337., y + 54., "Password:", 14., WHITE);
            ui.put(
                rect(r.right() - 246., y + 41., 232., 27.),
                egui::TextEdit::singleline(&mut app.review.password)
                    .password(true)
                    .hint_text("Server password"),
            );
        }
        // Keep the action area reachable even at minimum window height.
        let middle = Rect::from_min_max(pos2(x, y + 72.), pos2(r.right(), r.bottom() - 234.));
        let mut inner =
            ui.child_ui_with_id_source(middle, egui::Layout::top_down(egui::Align::Min), "body");
        super::widgets::scroll(&mut inner);
        egui::ScrollArea::vertical()
            .id_source(("server-review", app.browser.more))
            .auto_shrink([false, false])
            .show(&mut inner, |ui| {
                let y = ui.cursor().top() - 72.;
                let compact = if middle.height() < 417. { 48. } else { 0. };
                let top = if app.browser.more {
                    details(ui, &s, x + 181., y + 96., true);
                    if button(
                        ui,
                        rect(x + 7., y + 326. - compact, 90., 34.),
                        "Show less",
                        false,
                    ) {
                        app.browser.more = false;
                    }
                    y + 381. - compact
                } else {
                    let summary = rect(x + 7., y + 77., w - 14., 34.);
                    border(ui, summary, LINE);
                    icon(
                        ui,
                        "ip",
                        crate::gui::art::get("sb_ip.png"),
                        rect(x + 14., y + 85., 18., 18.),
                        TEXT,
                    );
                    text(
                        ui,
                        x + 40.,
                        y + 94.,
                        format!("{} : {}", s.ip, s.port),
                        14.,
                        WHITE,
                    );
                    icon(
                        ui,
                        "map",
                        crate::gui::art::get("sb_map.png"),
                        rect(x + 202., y + 85., 18., 18.),
                        TEXT,
                    );
                    text(ui, x + 232., y + 94., &s.map, 14., WHITE);
                    if button(
                        ui,
                        rect(r.right() - 94., y + 78., 86., 32.),
                        "Show more",
                        false,
                    ) {
                        app.browser.more = true;
                    }
                    y + 128.
                };
                let mut top = top;
                if let Some(card) = req.and_then(|r| r.card.as_ref()) {
                    let has_wipe = card.wipe_schedule.is_some()
                        || card.last_wipe.is_some()
                        || card.next_wipe.is_some();
                    let rules_shown = card.rules.len().min(6);
                    let card_h = 34.
                        + if card.tagline.is_some() { 20. } else { 0. }
                        + if has_wipe { 20. } else { 0. }
                        + rules_shown as f32 * 17.
                        + 12.;
                    let card_r = rect(x + 7., top, w - 14., card_h);
                    panel(ui, card_r, Color32::from_rgb(0x10, 0x20, 0x1A));
                    border(ui, card_r, Color32::from_rgb(0x00, 0xD0, 0x84));
                    text(
                        ui,
                        card_r.left() + 12.,
                        card_r.top() + 17.,
                        "VERIFIED OWNER CARD",
                        12.,
                        Color32::from_rgb(0x88, 0xFF, 0xCC),
                    );
                    let mut btn_x = card_r.right() - 10.;
                    if let Some(site) = &card.website {
                        btn_x -= 92.;
                        if button(
                            ui,
                            rect(btn_x, card_r.top() + 6., 86., 24.),
                            "Website ↗",
                            false,
                        ) {
                            super::pages::steam_link(ui, app, site);
                        }
                    }
                    if let Some(disc) = &card.discord {
                        btn_x -= 92.;
                        if button(
                            ui,
                            rect(btn_x, card_r.top() + 6., 86., 24.),
                            "Discord ↗",
                            false,
                        ) {
                            super::pages::steam_link(ui, app, disc);
                        }
                    }
                    let mut cy = card_r.top() + 36.;
                    if let Some(tag) = &card.tagline {
                        text(ui, card_r.left() + 12., cy, tag, 13.5, WHITE);
                        cy += 20.;
                    }
                    if has_wipe {
                        let mut wp = Vec::new();
                        if let Some(s) = &card.wipe_schedule {
                            wp.push(format!("Wipe: {s}"));
                        }
                        if let Some(s) = &card.last_wipe {
                            wp.push(format!("Last: {s}"));
                        }
                        if let Some(s) = &card.next_wipe {
                            wp.push(format!("Next: {s}"));
                        }
                        text(ui, card_r.left() + 12., cy, wp.join(" · "), 12.5, MUTED);
                        cy += 20.;
                    }
                    for (ri, rule) in card.rules.iter().take(6).enumerate() {
                        text(
                            ui,
                            card_r.left() + 12.,
                            cy,
                            format!("{}. {rule}", ri + 1),
                            12.,
                            TEXT,
                        );
                        cy += 17.;
                    }
                    top += card_h + 10.;
                }
                if !missing.is_empty() && (app.review.estimate_loading || app.review.estimate.is_some()) {
                    let est_r = rect(x, top, w, 34.);
                    let (bg, br, msg, fg) = if app.review.estimate_loading {
                        (
                            Color32::from_gray(28),
                            LINE,
                            format!(
                                "Estimating download size for {} missing mod(s)…",
                                missing.len()
                            ),
                            MUTED,
                        )
                    } else if let Some((health, summary)) = app
                        .review
                        .estimate
                        .as_ref()
                        .and_then(|e| e.summary_for(&missing))
                    {
                        match health {
                            super::telemetry::DiskHealth::Ok => (
                                Color32::from_rgb(0x11, 0x3A, 0x29),
                                Color32::from_rgb(0x00, 0xD0, 0x84),
                                summary,
                                Color32::from_rgb(0x88, 0xFF, 0xCC),
                            ),
                            super::telemetry::DiskHealth::Low => (
                                Color32::from_rgb(0x52, 0x34, 0x0A),
                                Color32::from_rgb(0xE0, 0xA8, 0x2E),
                                summary,
                                Color32::from_rgb(0xFF, 0xD6, 0x85),
                            ),
                            super::telemetry::DiskHealth::Insufficient => (
                                Color32::from_rgb(0x4A, 0x10, 0x10),
                                RED_HOVER,
                                summary,
                                Color32::from_rgb(0xFF, 0x9E, 0x9E),
                            ),
                        }
                    } else {
                        (Color32::from_gray(28), LINE, String::new(), MUTED)
                    };
                    if !msg.is_empty() {
                        ui.painter().rect_filled(est_r, 0., bg);
                        border(ui, est_r, br);
                        text(ui, est_r.left() + 12., est_r.center().y, msg, 12.5, fg);
                        top += 42.;
                    }
                }
                panel(ui, rect(x, top, w, 42.), LINE);
                text(
                    ui,
                    x + 7.,
                    top + 21.,
                    "Content required by server",
                    14.,
                    TEXT,
                );
                let active_diff = req.and_then(|r| r.diff.as_ref());
                if let Some(diff) = active_diff {
                    let now_secs = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let msg = diff.summary(now_secs);
                    let col = if diff.is_empty() {
                        Color32::from_rgb(0x88, 0xFF, 0xCC)
                    } else {
                        Color32::from_rgb(0xFF, 0xC6, 0x5C)
                    };
                    let drect = ui.painter().display_text(
                        pos2(r.right() - 12., top + 21.),
                        Align2::RIGHT_CENTER,
                        &msg,
                        FontId::proportional(12.5),
                        col,
                    );
                    if !diff.removed.is_empty() {
                        let rem = format!(
                            "Removed since last join: {}",
                            diff.removed
                                .iter()
                                .map(u64::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                        ui.interact(drect, ui.id().with("diff-tip"), Sense::hover())
                            .on_hover_text(rem);
                    }
                }
                if let Some(req)=req{
                    let extra_removed = usize::from(active_diff.is_some_and(|d| !d.removed.is_empty()));
                    let count=req.items.len().max(1) + extra_removed;
                    panel(ui,rect(x,top+42.,w,32.*count as f32),Color32::from_gray(35));
                    if req.items.is_empty(){text(ui,x+14.,top+58.,if ready{"No additional Workshop mods required"}else{"No usable mod records received"},14.,TEXT);}
                    let first=((ui.clip_rect().top()-top-42.)/32.).floor().max(0.) as usize;
                    let mut picked_local: Option<(usize, std::path::PathBuf)> = None;
                    for (i,item) in req.items.iter().enumerate().skip(first){
                        let cy=top+58.+32.*i as f32;
                        if cy+16.<ui.clip_rect().top(){continue}
                        if cy-16.>ui.clip_rect().bottom(){break}
                        let live_state = item.id.and_then(|id| {
                            app.steam
                                .client
                                .as_ref()
                                .map(|c| c.ugc().item_state(steamworks::PublishedFileId(id)))
                        });
                        let is_downloading = item.id.is_some_and(|id| app.steam.busy(id))
                            || live_state.is_some_and(|st| {
                                st.intersects(
                                    steamworks::ItemState::DOWNLOADING
                                        | steamworks::ItemState::DOWNLOAD_PENDING,
                                )
                            });
                        let mod_size = item
                            .id
                            .filter(|id| missing.contains(id) && !is_downloading)
                            .and_then(|id| {
                                app.review
                                    .estimate
                                    .as_ref()
                                    .and_then(|e| e.sizes.get(&id).copied())
                                    .filter(|&b| b > 0)
                            });
                        let state = match item.id {
                            None if item.local_path.is_some() => "Local mod".to_owned(),
                            None => "Local / missing".to_owned(),
                            Some(_)
                                if matches!(status, Some(ListStatus::SteamUnavailable { first, .. }) if i == first) =>
                            {
                                "Unverified".to_owned()
                            }
                            Some(_) if is_downloading => "Downloading…".to_owned(),
                            Some(id) if missing.contains(&id) => match mod_size {
                                Some(sz) => {
                                    format!("Not installed ({})", super::downloads::format_bytes(sz))
                                }
                                None => "Not installed".to_owned(),
                            },
                            Some(_)
                                if live_state.is_some_and(|st| {
                                    st.contains(steamworks::ItemState::NEEDS_UPDATE)
                                }) =>
                            {
                                "Update available".to_owned()
                            }
                            _ => "Installed".to_owned(),
                        };
                        let pill_kind = item.id.and_then(|id| {
                            let d = active_diff?;
                            if d.added.contains(&id) {
                                Some(("NEW", Color32::from_rgb(0x11, 0x3A, 0x29), Color32::from_rgb(0x00, 0xD0, 0x84)))
                            } else if d.updated.contains(&id) {
                                Some(("UPDATED", Color32::from_rgb(0x52, 0x34, 0x0A), Color32::from_rgb(0xE0, 0xA8, 0x2E)))
                            } else {
                                None
                            }
                        });
                        let state_x = if mod_size.is_some() {
                            r.right() - 252.
                        } else if item.id.is_none() && item.local_path.is_none() {
                            r.right() - 230.
                        } else {
                            r.right() - 210.
                        };
                        let pill_right = state_x - 10.;
                        let pill_w = pill_kind.map_or(0., |(pl, _, _)| {
                            (if pl == "NEW" { 42. } else { 68. }) + 8.
                        });
                        let name_w = (pill_right - pill_w - (x + 14.) - 6.).max(60.);
                        ui.painter().with_clip_rect(rect(x+10.,cy-15.,name_w,30.)).display_text(pos2(x+14.,cy),Align2::LEFT_CENTER,&item.name,FontId::proportional(14.),TEXT);
                        if let Some((plabel, pfill, pstroke)) = pill_kind {
                            let pw = if plabel == "NEW" { 42. } else { 68. };
                            let pr = rect(pill_right - pw, cy - 9., pw, 18.);
                            ui.painter().rect_filled(pr, 3., pfill);
                            border(ui, pr, pstroke);
                            ui.painter().display_text(pr.center() - vec2(0., 0.5), Align2::CENTER_CENTER, plabel, FontId::proportional(10.5), WHITE);
                        }
                        let state_font = if mod_size.is_some() { 12.5 } else { 14. };
                        let state_col = if state == "Installed" {
                            TEXT
                        } else if state == "Local mod" {
                            Color32::from_rgb(0x00, 0xE0, 0x90)
                        } else if state == "Update available"
                            || state == "Downloading…"
                            || state == "Local / missing"
                        {
                            Color32::from_rgb(0xE0, 0xA8, 0x2E)
                        } else {
                            RED_HOVER
                        };
                        text(ui, state_x, cy, state, state_font, state_col);
                        if let Some(id)=item.id{
                            if button(ui,rect(r.right()-90.,cy-13.,82.,26.),"Workshop",false){super::pages::steam_link(ui,app,&format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}"));}
                        } else if let Some(lp) = &item.local_path {
                            if button(ui, rect(r.right() - 90., cy - 13., 82., 26.), "Folder", false) {
                                let dir = app.paths.game_dir.join(lp);
                                if let Err(e) = crate::winproc::open_folder_in_explorer(&dir) {
                                    app.fail(e);
                                }
                            }
                        } else if button(ui, rect(r.right() - 102., cy - 13., 94., 26.), "Pick folder…", false) {
                            if let Some(dir) = app.views.pick_folder("Select local mod folder") {
                                picked_local = Some((i, dir));
                            }
                        }
                    }
                    if let Some((idx, dir)) = picked_local {
                        if let Some(stored) = super::mods_page::register_local_mod(app, &dir) {
                            if let Some(Ok(cur_req)) = app.review.result.as_mut() {
                                let mut updated: Vec<review::Required> =
                                    cur_req.items.iter().cloned().collect();
                                if let Some(it) = updated.get_mut(idx) {
                                    it.local_path = Some(stored);
                                }
                                cur_req.items = updated.into();
                                review::resolve_local_mods(cur_req, &app.mod_list);
                            }
                        } else {
                            app.fail("Selected folder is not a valid local mod (needs addons/, mod.cpp, meta.cpp, or config.cpp).");
                        }
                    }
                    if let Some(diff) = active_diff.filter(|d| !d.removed.is_empty()) {
                        let ry = top + 58. + 32. * req.items.len().max(1) as f32;
                        let txt = format!(
                            "Removed since last join ({}): {}",
                            diff.removed.len(),
                            diff.removed
                                .iter()
                                .take(6)
                                .map(u64::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                        text(ui, x + 14., ry, txt, 12.5, MUTED);
                    }
                    ui.allocate_space(vec2(w,top+42.+count as f32*32.-(y+72.)));
                }else{
                panel(ui, rect(x, top + 42., w, 66.), Color32::from_gray(35));
                ui.painter().display_text(
                    pos2(r.center().x, top + 62.),
                    Align2::CENTER_CENTER,
                    if loading{"Checking server…"}else{"Mod list unavailable"},
                    FontId::proportional(14.),
                    MUTED,
                );
                ui.painter().display_text(
                    pos2(r.center().x, top + 94.),
                    Align2::CENTER_CENTER,
                    "The list of required mods might be incomplete",
                    FontId::proportional(14.),
                    RED,
                );
                ui.allocate_space(vec2(w, top + 108. - (y + 72.)));}
            });
        let bottom = r.bottom();
        ui.painter()
            .hline(r.x_range(), bottom - 234., Stroke::new(1_f32, LINE));
        let offline = app.offline();
        if let Some(editor) = app.review.discovery.as_mut() {
            let left = x + 18.;
            let top = bottom - 234.;
            let waiting = editor.poll();
            if waiting {
                ctx.request_repaint_after(Duration::from_millis(80));
            }
            use review::discovery::Mode;
            let mode = app.peers.mode();
            text(
                ui,
                left,
                top + 21.,
                match mode {
                    Mode::Off => "Peer discovery  ·  Off",
                    Mode::Lan => "Peer discovery  ·  Local network",
                    Mode::Internet => "Peer discovery  ·  Internet and local network",
                },
                16.,
                WHITE,
            );
            text(ui,left,top+46.,"Peers see your IP and a server fingerprint. Internet mode also uses the public BitTorrent DHT.",14.,MUTED);
            for (offset, width, label, choice) in [
                (0., 120., "Off", Mode::Off),
                (132., 180., "Local network", Mode::Lan),
                (324., 210., "Internet + local network", Mode::Internet),
            ] {
                if button(
                    ui,
                    rect(left + offset, top + 65., width, 33.),
                    label,
                    mode == choice,
                ) && !offline
                    && !app.safe_mode
                    && choice != mode
                {
                    match app.peers.configure(choice) {
                        Ok(()) => {
                            app.review.target = None;
                            app.query_requirements(&s);
                            return;
                        }
                        Err(e) => editor.message = e.to_string(),
                    }
                }
            }
            if app.safe_mode {
                editor.message = "Peer discovery is disabled in safe mode.".into();
            }
            let eligible = editor.public_server();
            let private_note = "This server is excluded from peer lookups and sharing. Local recovery is still available.";
            if let Some((at, ids)) = &editor.last {
                let mins = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
                    .saturating_sub(*at)
                    / 60;
                text(ui,left,top+119.,format!("Last setup · {} mods · {mins} min ago. Confirm only if you reached gameplay on this server.",ids.len()),14.,WHITE);
                text(
                    ui,
                    left,
                    top + 141.,
                    if eligible {
                        "Sharing publishes this signed order and launch time while open, up to 24 hours. Off stops all sharing."
                    } else {
                        private_note
                    },
                    14.,
                    MUTED,
                );
                if !waiting && !app.running && !offline {
                    let save = button(
                        ui,
                        rect(left, top + 181., 205., 36.),
                        "I joined · Save locally",
                        false,
                    );
                    let share = editor.shareable(&app.peers)
                        && button(
                            ui,
                            rect(left + 216., top + 181., 205., 36.),
                            "I joined · Share with peers",
                            false,
                        );
                    if save || share {
                        if let Err(e) = editor.confirm(&s, share, &app.peers) {
                            editor.message = e.to_string();
                        }
                    }
                }
            } else {
                text(
                    ui,
                    left,
                    top + 119.,
                    if eligible {
                        "No recent setup recorded for this server. You can use lookups without contributing."
                    } else {
                        private_note
                    },
                    14.,
                    WHITE,
                );
                text(ui,left,top+141.,"After playing, reopen Discovery to confirm your join. Sharing requires a separate click.",14.,MUTED);
            }
            text(ui, left, top + 163., &editor.message, 14., WHITE);
            if button(
                ui,
                rect(r.right() - 135., top + 181., 117., 36.),
                "Back",
                false,
            ) || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                app.review.discovery = None;
            }
            return;
        }
        if let Some(url) = app.review.editing_source.as_mut() {
            text(
                ui,
                x + 20.,
                bottom - 201.,
                "Server manifest URL",
                16.,
                WHITE,
            );
            text(
                ui,
                x + 20.,
                bottom - 175.,
                "Saved for this server only. The launcher checks it each time you open setup.",
                14.,
                MUTED,
            );
            let field = input(
                ui,
                rect(x + 20., bottom - 146., w - 40., 36.),
                url,
                "https://server.example/mods.json",
                "server-manifest-url",
            );
            if field.changed() {
                app.review.source_error = None;
            }
            let save = button(
                ui,
                rect(x + 20., bottom - 88., 152., 38.),
                "Save and check",
                true,
            );
            let remove = button(ui, rect(x + 184., bottom - 88., 114., 38.), "Remove", false);
            let cancel = button(
                ui,
                rect(r.right() - 134., bottom - 88., 114., 38.),
                "Cancel",
                false,
            ) || ui.input(|i| i.key_pressed(egui::Key::Escape));
            if save || remove {
                match review::set_source(&s, if remove { "" } else { url.as_str() }) {
                    Ok(()) => {
                        app.review.target = None;
                        app.query_requirements(&s);
                    }
                    Err(e) => {
                        app.review.source_error = Some(e.to_string());
                    }
                }
            } else if cancel {
                app.review.editing_source = None;
                app.review.source_error = None;
            }
            return;
        }
        let choice = |offset: f32, title: &str, note: &str, red: bool| {
            let bounds = rect(x + 12., bottom - offset, w - 24., 59.);
            let click = button(ui, bounds, "", red);
            let c = pos2(x + 35., bounds.center().y);
            ui.painter().line_segment(
                [c - vec2(9., 0.), c + vec2(8., 0.)],
                Stroke::new(3_f32, WHITE),
            );
            ui.painter().add(egui::Shape::line(
                vec![c + vec2(1., -7.), c + vec2(9., 0.), c + vec2(1., 7.)],
                Stroke::new(3_f32, WHITE),
            ));
            border(ui, bounds, LINE);
            text(ui, x + 62., bounds.top() + 20., title, 16., WHITE);
            text(
                ui,
                x + 62.,
                bounds.top() + 39.,
                note,
                14.,
                if red { TEXT } else { MUTED },
            );
            click
        };
        if choice(
            204.,
            if store.is_some() {
                "VIEW REQUIRED DLC IN STEAM"
            } else if blocked {
                "RECHECK COMPATIBILITY"
            } else if loading {
                "CHECKING SERVER…"
            } else if ready && s.locked && app.review.password.is_empty() {
                "ENTER SERVER PASSWORD"
            } else if !ready {
                "IMPORT COMPLETE MOD LIST"
            } else if downloading {
                "DOWNLOADING WORKSHOP MODS…"
            } else if matches!(status, Some(ListStatus::Suggested { .. })) && !app.review.confirm {
                "REVIEW RECOVERED MODS"
            } else if subscriptions == 0 && app.review.confirm {
                "CONFIRM RECOVERED MODS AND JOIN"
            } else if subscriptions == 0 {
                "VERIFY MODS AND JOIN"
            } else if app.review.confirm {
                "CONFIRM SUBSCRIPTIONS AND JOIN"
            } else {
                "DOWNLOAD REQUIRED MODS"
            },
            if let Some((_, name)) = store {
                name
            } else if blocked {
                "Resolve the compatibility issue above, then retry."
            } else if ready && s.locked && app.review.password.is_empty() {
                "Enter the password above. It is only used for this launch."
            } else if loading {
                "Checking compatibility and resolving mods. Close to cancel."
            } else if downloading {
                "Wait for Steam to finish, then choose setup and join."
            } else if !ready {
                "Choose the server owner's .html, .preset2, or .txt list of Workshop IDs."
            } else if matches!(status, Some(ListStatus::Suggested { .. })) && !app.review.confirm {
                "Check the suggested list above. The next step asks for confirmation."
            } else if subscriptions > 0 {
                &confirm_note
            } else {
                "Set up the required mods and join the server."
            },
            true,
        ) {
            if let Some((id, _)) = store {
                super::pages::steam_link(
                    ui,
                    app,
                    &format!("https://store.steampowered.com/app/{id}/"),
                );
            } else if blocked {
                app.review.target = None;
                app.query_requirements(&s);
            } else if !loading && !ready {
                app.import_server_list();
            } else if !loading && !downloading && (!s.locked || !app.review.password.is_empty()) {
                app.review_action(&s, false);
            }
        }
        let enabled_mod_count = app.mod_list.iter().filter(|m| m.enabled).count();
        let current_mods_note = if s.locked && app.review.password.is_empty() {
            "Enter the server password above first.".to_owned()
        } else if blocked {
            "Resolve the compatibility issue above first.".to_owned()
        } else if enabled_mod_count == 0 {
            "Join vanilla (no mods checked on your Mods page).".to_owned()
        } else if enabled_mod_count == 1 {
            "Join immediately using the 1 mod checked on your Mods page.".to_owned()
        } else {
            format!("Join immediately using the {enabled_mod_count} mods checked on your Mods page.")
        };
        if choice(
            136.,
            "JOIN WITH CURRENT MODS",
            &current_mods_note,
            false,
        ) && !loading
            && !blocked
            && (!s.locked || !app.review.password.is_empty())
        {
            connect(app, s.clone());
            return;
        }
        if !loading
            && button(
                ui,
                rect(x + 12., bottom - 46., 145., 35.),
                "Manifest URL",
                false,
            )
        {
            if app.offline() {
                return;
            }
            app.review.editing_source = Some(review::source(&s).unwrap_or_default());
            app.review.confirm = false;
            return;
        }
        if !loading {
            let watching = app.watcher.is_watching(&s);
            if button(
                ui,
                rect(r.right() - 390., bottom - 46., 116., 35.),
                if watching { "Stop watch" } else { "Watch slot" },
                watching,
            ) {
                if watching {
                    app.watcher.stop();
                } else if let Err(e) = app.watcher.start(s.clone(), app.watch_auto_join) {
                    app.fail(e);
                }
                return;
            }
        }
        if !loading
            && button(
                ui,
                rect(r.right() - 263., bottom - 46., 140., 35.),
                "Discovery",
                false,
            )
        {
            app.review.discovery = Some(review::discovery::Editor::open(&s));
            app.review.confirm = false;
            return;
        }
        if !loading {
            let mut next_x = x + 169.;
            if button(ui, rect(next_x, bottom - 46., 96., 35.), "Retry", false) {
                app.review.target = None;
                app.query_requirements(&s);
                return;
            }
            next_x += 108.;
            if ready && source_message.is_some()
                && button(
                    ui,
                    rect(next_x, bottom - 46., 152., 35.),
                    "Import mod list",
                    false,
                )
            {
                app.import_server_list();
                return;
            }
        }
        if button(
            ui,
            rect(r.right() - 111., bottom - 46., 100., 35.),
            "Close",
            false,
        ) || ui.input(|i| i.key_pressed(egui::Key::Escape))
        {
            app.browser.mods = false;
        }
    });
}
fn filters(ui: &mut egui::Ui, b: &mut Browser, area: Rect) {
    egui::Area::new(egui::Id::new("filter-popup"))
        .movable(false)
        .order(egui::Order::Foreground)
        .fixed_pos(area.min)
        .show(ui.ctx(), |ui| {
            let (r, _) = ui.allocate_exact_size(area.size(), Sense::click());
            panel(ui, r, BLACK);
            let x = r.center().x - 100.;
            for (i, label) in [
                "Server Name",
                "IP Address",
                "Map Name",
                "Max Ping",
                "Players",
                "Game Time",
                "3rd Person View",
                "Mods",
            ]
            .iter()
            .enumerate()
            {
                let y = r.top() + 30. + 31.5 * i as f32;
                ui.painter().display_text(
                    pos2(x - 9., y),
                    Align2::RIGHT_CENTER,
                    label,
                    FontId::proportional(14.),
                    WHITE,
                );
                let field = rect(x, y - 14., 198., 28.);
                if i < 4 {
                    let resp = input(ui, field, &mut b.criteria[i], "", i);
                    if i == 0 && b.focus_filter {
                        resp.request_focus();
                        b.focus_filter = false;
                    }
                } else if i < 6 {
                    let choices = if i == 4 {
                        ["(Any)", "Empty", "Occupied"]
                    } else {
                        ["(Any)", "Day", "Night"]
                    };
                    super::pages::combo(ui, field, label, &choices, &mut b.choices[i - 4]);
                } else {
                    for (j, choice) in ["Any", "Enabled", "Disabled"].iter().enumerate() {
                        let item = rect(x + j as f32 * 66., y - 14., 66., 28.);
                        let on = b.choices[i - 4] == j;
                        panel(ui, item, if on { TEXT } else { BLACK });
                        border(ui, item, LINE);
                        ui.painter().display_text(
                            item.center(),
                            Align2::CENTER_CENTER,
                            choice,
                            FontId::proportional(14.),
                            if on { BLACK } else { WHITE },
                        );
                        if hit(ui, item, (i, j)).clicked() {
                            b.choices[i - 4] = j;
                        }
                    }
                }
            }
            for (i, label) in [
                "No password required",
                "Hide full servers",
                "Hide empty servers",
            ]
            .iter()
            .enumerate()
            {
                check(
                    ui,
                    x + 214.,
                    r.top() + 30. + 31.5 * i as f32,
                    label,
                    &mut b.flags[i],
                    label,
                );
            }
        });
}
pub fn ui(ui: &mut egui::Ui, app: &mut LauncherApp) {
    let bounds = ui.max_rect();
    let right = bounds.right();
    let bottom = bounds.bottom();
    let bar = toolbar(ui);
    search(
        ui,
        rect(238., 123., right - 505., 35.),
        &mut app.search,
        "Search servers or tags: map:sakhal ping:<80 1pp modded friend (Ctrl+F)",
    );
    let toggle = rect(right - 267., 123., 60., 34.);
    if button(ui, toggle, "Filters", true) {
        app.browser.filter = !app.browser.filter;
        app.browser.focus_filter = app.browser.filter;
        app.browser.sort = false;
    }
    let refresh = rect(right - 37., 123., 34., 34.);
    draw_icon(ui, app.icons.refresh.as_ref(), refresh.shrink(7.), WHITE);
    if hit(ui, refresh, "refresh").clicked() {
        if app.tab.public() {
            app.warm_lists(true);
        } else {
            app.tab.refresh(app);
        }
    }
    let visible_len = app
        .browser
        .visible_cached_with(
            &app.servers,
            &app.search,
            app.tab,
            browser::SearchContext {
                friends: Some(&app.friends),
                intel: Some(&app.intel),
            },
        )
        .len();
    text(ui, right - 200., 140., "Servers:", 14., MUTED);
    text(
        ui,
        right - 136.,
        140.,
        format!("{visible_len} / {}", app.servers.len()),
        14.,
        WHITE,
    );
    let (header, _) = ui.allocate_exact_size(vec2(bar.width(), 32.), Sense::hover());
    shade(ui, rect(236., 161., header.width(), 30.), 128);
    for (index, (x, label)) in [
        (396., "Name"),
        (right - 470., "Map Name"),
        (right - 371., "Time"),
        (right - 288., "Players"),
        (right - 210., "Ping"),
    ]
    .iter()
    .enumerate()
    {
        let r = ui.painter().display_text(
            pos2(*x, 175.),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(14.),
            WHITE,
        );
        if hit(ui, r, ("order", index)).clicked() {
            let key = [2, 3, 4, 5, 1][index];
            app.browser.reverse = app.browser.order == key && !app.browser.reverse;
            app.browser.order = key;
        }
    }
    let sort = rect(right - 64., 161., 64., 30.);
    text(ui, right - 54., 175., "Sort", 14., WHITE);
    draw_icon(
        ui,
        app.icons.sort.as_ref(),
        rect(right - 22., 168., 16., 16.),
        MUTED,
    );
    if hit(ui, sort, "sort").clicked() {
        app.browser.sort = !app.browser.sort;
        app.browser.filter = false;
    }
    let mut join = None;
    let mut fav_changed = false;
    let mut note_changed = false;
    let mut watch_action: Option<(ServerRow, bool)> = None;
    let mut open_url: Option<String> = None;
    let mut probe_request: Option<ServerRow> = None;
    let mut compare_toggle: Option<ServerRow> = None;
    let visible = {
        let _ = app.browser.visible_cached_with(
            &app.servers,
            &app.search,
            app.tab,
            browser::SearchContext {
                friends: Some(&app.friends),
                intel: Some(&app.intel),
            },
        );
        app.browser.take_cached_visible()
    };
    let mut scratch = String::with_capacity(32);
    egui::ScrollArea::vertical()
        .id_source(app.tab)
        .auto_shrink([false, false])
        .max_height((bottom - 248.).max(36.))
        .show(ui, |ui| {
            if visible.is_empty() {
                let label = match app.tab {
                    list if list.public() && app.steam.fetching && app.servers.is_empty() => {
                        "Requesting server names from Steam…"
                    }
                    ServerList::Friends => {
                        "Here are the servers your Steam friends are playing on at the moment."
                    }
                    ServerList::Community if app.servers.is_empty() => {
                        "No cached community listings available."
                    }
                    _ => "No matching servers",
                };
                ui.painter().display_text(
                    pos2(bounds.center().x, 215.),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(14.),
                    TEXT,
                );
            }
            // Skip whole offscreen ranges, accounting for the one expanded row.
            let row_h = if app.views.compact_servers {
                30.0_f32
            } else {
                ROW_H
            };
            let start = ui.cursor().top();
            let expanded = app
                .selected
                .and_then(|idx| visible.iter().position(|&i| i == idx));
            let top = |i: usize| {
                start
                    + i as f32 * row_h
                    + if expanded.is_some_and(|j| i > j) {
                        316.
                    } else {
                        0.
                    }
            };
            let clip = ui.clip_rect();
            let mut first = 0;
            let mut last = visible.len();
            while first < last {
                let mid = (first + last) / 2;
                if top(mid + 1) < clip.top() {
                    first = mid + 1
                } else {
                    last = mid
                }
            }
            if first > 0 {
                ui.add_space(top(first) - start);
            }
            for (index, &i) in visible.iter().enumerate().skip(first) {
                if top(index) > clip.bottom() {
                    ui.add_space(top(visible.len()) - top(index));
                    break;
                }
                let s = &mut app.servers[i];
                let pkey = (s.ip.clone(), s.port);
                let probe_res = app.ping_probes.get(&pkey);
                let is_probing = app.ping_probing.contains(&pkey);
                let in_compare = app
                    .compare_slots
                    .iter()
                    .flatten()
                    .any(|e| e.row.ip == s.ip && e.row.port == s.port);
                let (toggled, connect) = row(
                    ui,
                    s,
                    i,
                    &mut app.selected,
                    &mut app.browser.mods,
                    &app.icons,
                    &app.friends,
                    &mut app.intel,
                    &app.watcher,
                    &mut app.watch_auto_join,
                    &mut watch_action,
                    &mut note_changed,
                    &mut app.browser.card_cache,
                    &mut open_url,
                    probe_res,
                    is_probing,
                    &mut probe_request,
                    in_compare,
                    &mut compare_toggle,
                    row_h,
                    &mut scratch,
                );
                if toggled {
                    fav_changed = true;
                    app.browser
                        .favorites
                        .retain(|f| f.ip != s.ip || f.port != s.port);
                    if s.fav {
                        app.browser.favorites.push(s.clone());
                    }
                }
                if connect {
                    join = Some(i);
                }
            }
        });
    app.browser.restore_cached_visible(visible);
    if note_changed {
        app.browser.bump_rev();
    }
    if let Some(url) = open_url {
        super::pages::steam_link(ui, app, &url);
    }
    if let Some(target) = compare_toggle {
        if let Some(pos) = app
            .compare_slots
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|e| e.row.ip == target.ip && e.row.port == target.port))
        {
            app.compare_slots[pos] = None;
        } else {
            let entry = super::compare::entry_for(target);
            if app.compare_slots[0].is_none() {
                app.compare_slots[0] = Some(entry);
            } else {
                app.compare_slots[1] = Some(entry);
            }
            if app.compare_slots[0].is_some() && app.compare_slots[1].is_some() {
                app.compare_open = true;
            }
        }
    }
    if let Some(target) = probe_request {
        if !app.offline() {
            if let Ok(ip) = target.ip.parse::<std::net::Ipv4Addr>() {
                let qport = target
                    .query
                    .rsplit_once(':')
                    .and_then(|(_, p)| p.parse::<u16>().ok())
                    .or_else(|| u16::try_from(target.port).ok().and_then(|p| p.checked_add(1)))
                    .unwrap_or(27016);
                let pkey = (target.ip.clone(), target.port);
                if app.ping_probing.insert(pkey.clone()) {
                    let tx_p = app.tx.clone();
                    let ctx_p = app.ui_context.clone();
                    let _ = std::thread::Builder::new()
                        .name("ping-probe".into())
                        .spawn(move || {
                            let res = super::telemetry::probe_server_a2s(ip, qport);
                            let _ = tx_p.send(GuiEvent::PingProbeReady(pkey, res));
                            ctx_p.request_repaint();
                        });
                }
            }
        }
    }
    if let Some((target_row, start)) = watch_action {
        if start {
            if let Err(e) = app.watcher.start(target_row, app.watch_auto_join) {
                app.fail(e);
            }
        } else {
            app.watcher.stop();
        }
    } else if app.watcher.target.is_some() {
        app.watcher.set_auto_join(app.watch_auto_join);
    }
    if fav_changed {
        app.browser.rebuild_fav_set();
        app.save_session();
        if app.tab == ServerList::Favorites {
            app.selected = None;
            app.servers.retain(|s| s.fav);
            app.browser.bump_rev();
        }
    }
    if let Some(i) = join.filter(|_| !app.browser.mods && !app.direct_open && !fav_changed) {
        if let Some(server) = app.servers.get(i).cloned() {
            app.selected = Some(i);
            app.begin_join(server);
        }
    }
    shade(ui, rect(236., bottom - 56., bounds.width(), 56.), 111);
    let progress;
    let note = if !app.steam.notice.is_empty() {
        &app.steam.notice
    } else if app.steam.fetching && app.tab.public() && !app.steam.live && !app.servers.is_empty() {
        "Showing cached results while Steam refreshes…"
    } else if app.steam.fetching && app.tab == ServerList::Official && !app.steam.live {
        "Checking official server signatures…"
    } else if app.tab.public() && app.steam.fetching && app.steam.live {
        let n = app
            .steam
            .catalogs
            .get(&app.tab)
            .map_or(0, |book| book.received);
        progress = format!(
            "Refreshing · {n} updated, {} cached",
            app.servers.len().saturating_sub(n)
        );
        &progress
    } else if app.steam.fetching {
        "Refreshing servers…"
    } else if app.steam.live {
        ""
    } else {
        match app.tab {
            list if list.public() && !app.servers.is_empty() => "Last named results from Steam",
            ServerList::Lan => "Localhost & saved LAN servers",
            ServerList::Friends if app.servers.is_empty() => {
                if app.steam.client.is_some() {
                    "No friends currently playing on a DayZ server."
                } else {
                    "Steam friend discovery unavailable"
                }
            }
            ServerList::Recent => "Recent launches and Steam history",
            _ => "",
        }
    };
    let collections = if app.tab == ServerList::Favorites {
        app.intel.all_collections()
    } else {
        Vec::new()
    };
    let cmp_count = app.compare_slots.iter().filter(|s| s.is_some()).count();
    let strip_right = if cmp_count > 0 {
        right - 318.
    } else {
        right - 174.
    };
    if !collections.is_empty() {
        let mut px = 247.;
        let py = bottom - 41.;
        let draw_pill = |ui: &mut egui::Ui, x: &mut f32, label: &str, active: bool, id_key: String| -> bool {
            let pw = (label.chars().count() as f32 * 6.8 + 18.).clamp(42., 140.);
            if *x + pw > strip_right {
                return false;
            }
            let pr = rect(*x, py, pw, 26.);
            let resp = hit(ui, pr, ("col-pill", id_key));
            ui.painter().rect_filled(
                pr,
                0.,
                if active {
                    accent()
                } else if resp.hovered() {
                    Color32::from_gray(42)
                } else {
                    Color32::from_gray(22)
                },
            );
            border(ui, pr, if active { accent_hover() } else { LINE });
            ui.painter().display_text(
                pr.center() - vec2(0., 0.5),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(12.),
                if active { WHITE } else { TEXT },
            );
            *x += pw + 6.;
            resp.clicked()
        };
        if draw_pill(
            ui,
            &mut px,
            "All",
            app.browser.active_collection.is_none(),
            "__all__".into(),
        ) {
            app.browser.active_collection = None;
        }
        for col in collections {
            let active = app
                .browser
                .active_collection
                .as_deref()
                .is_some_and(|cur| cur.eq_ignore_ascii_case(&col));
            if draw_pill(ui, &mut px, &col, active, col.clone()) {
                app.browser.active_collection = if active { None } else { Some(col) };
            }
        }
    } else {
        text(ui, 247., bottom - 28., note, 14., MUTED);
    }
    let mut left_btn_x = right - 164.;
    if cmp_count > 0 {
        left_btn_x -= 142.;
        if button(
            ui,
            rect(left_btn_x, bottom - 46., 132., 35.),
            &format!("Compare ({cmp_count}/2)"),
            false,
        ) {
            app.compare_open = true;
        }
    }
    if app.tab == ServerList::Lan {
        let ls_label = if matches!(app.local_server_state, super::LocalServerState::Idle) {
            "Local Test Server…"
        } else {
            "Local Server Active…"
        };
        left_btn_x -= 166.;
        if button(
            ui,
            rect(left_btn_x, bottom - 46., 156., 35.),
            ls_label,
            false,
        ) {
            app.open_local_server_modal();
        }
    }
    if button(
        ui,
        rect(right - 164., bottom - 46., 154., 35.),
        "DIRECT CONNECT",
        true,
    ) {
        app.direct_open = true;
        app.browser.invalid_address = false;
        app.browser.focus_ip = true;
    }
    if app.browser.filter {
        let area = rect(236., 158., right - 443., 289.);
        filters(ui, &mut app.browser, area);
        if dismissed(ui, area.union(toggle)) {
            app.browser.filter = false;
        }
    }
    if app.browser.sort {
        let area = rect(right - 158., 192., 152., 374.);
        if let Some(i) = choice_menu(
            ui,
            &[app.browser.order, if app.browser.reverse { 9 } else { 8 }],
            "sort-popup",
            area,
            &[
                "Default (none)",
                "Ping",
                "Server Name",
                "Map Name",
                "Game Time",
                "Players",
                "Relative Fullness",
                "Slots",
                "Ascending",
                "Descending",
            ],
        ) {
            if i < 8 {
                app.browser.order = i;
            } else {
                app.browser.reverse = i == 9;
            }
            app.browser.sort = false;
        }
        if dismissed(ui, area.union(sort)) {
            app.browser.sort = false;
        }
    }
    if app.direct_open {
        direct(ui.ctx(), app);
    }
    if app.browser.mods {
        server_mods(ui.ctx(), app);
    }
    if !app.browser.mods {
        app.review.automatic = false;
        app.review.row = None;
        app.review.target = None;
        app.review.password.clear();
        app.review.confirm = false;
    }
    if app.compare_open {
        compare_modal(ui.ctx(), app);
    }
}

fn compare_modal(ctx: &egui::Context, app: &mut LauncherApp) {
    let screen = ctx.screen_rect();
    let mut close = false;
    let mut swap = false;
    let mut clear = false;
    let mut join_row: Option<ServerRow> = None;

    let installed: rustc_hash::FxHashSet<u64> = app
        .mod_list
        .iter()
        .filter(|m| !m.path.starts_with("steam:"))
        .filter_map(|m| m.steam_id)
        .collect();
    let a = app.compare_slots[0].clone();
    let b = app.compare_slots[1].clone();
    let diff = match (&a, &b) {
        (Some(ea), Some(eb)) if ea.has_snapshot && eb.has_snapshot => Some(
            super::compare::compute_compare(&ea.mod_ids, &eb.mod_ids, &installed),
        ),
        _ => None,
    };
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    egui::Area::new(egui::Id::new("server-compare-modal"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(0., 0.))
        .show(ctx, |ui| {
            ui.painter()
                .rect_filled(screen, 0., Color32::from_rgba_unmultiplied(0, 0, 0, 170));
            ui.interact(screen, egui::Id::new("compare-scrim"), Sense::click());
            let w = (screen.width() - 120.).clamp(660., 920.);
            let h = (screen.height() - 120.).clamp(400., 600.);
            let r = Rect::from_center_size(screen.center(), vec2(w, h));
            let x = r.left();
            panel(ui, r, Color32::from_gray(18));
            border(ui, r, LINE);
            panel(ui, rect(x, r.top(), w, 46.), Color32::from_gray(28));
            text(
                ui,
                x + 16.,
                r.top() + 23.,
                "Side-by-Side Server Compare",
                16.,
                WHITE,
            );
            if let Some(d) = &diff {
                ui.painter().display_text(
                    pos2(r.right() - 16., r.top() + 23.),
                    Align2::RIGHT_CENTER,
                    format!("{} shared mods", d.shared.len()),
                    FontId::proportional(13.),
                    Color32::from_rgb(0x88, 0xFF, 0xCC),
                );
            }

            let col_w = (w - 42.) * 0.5;
            let body_top = r.top() + 58.;
            let body_h = h - 120.;
            for (slot_idx, entry) in [a.as_ref(), b.as_ref()].into_iter().enumerate() {
                let cx = x + 14. + slot_idx as f32 * (col_w + 14.);
                let col_r = rect(cx, body_top, col_w, body_h);
                panel(ui, col_r, Color32::from_gray(13));
                border(ui, col_r, LINE);
                let Some(ent) = entry else {
                    ui.painter().display_text(
                        col_r.center(),
                        Align2::CENTER_CENTER,
                        "Pin another server using Compare on an expanded row",
                        FontId::proportional(13.),
                        MUTED,
                    );
                    continue;
                };
                let srv = &ent.row;
                let mut cy = col_r.top() + 20.;
                ui.painter()
                    .with_clip_rect(rect(cx + 12., cy - 12., col_w - 24., 24.))
                    .display_text(
                        pos2(cx + 12., cy),
                        Align2::LEFT_CENTER,
                        srv.display_name().unwrap_or(&srv.ip),
                        FontId::proportional(15.),
                        WHITE,
                    );
                cy += 26.;
                let key = super::intel::key_for(srv);
                let ping_str = srv
                    .ping_ms
                    .map_or("–".to_owned(), |p| format!("{p} ms"));
                let players_str = format!(
                    "{} / {}",
                    srv.players.map_or("–".into(), |v| v.to_string()),
                    srv.max_players.map_or("–".into(), |v| v.to_string())
                );
                let time_str = super::telemetry::sun_countdown(&srv.tags)
                    .map_or("–".to_owned(), |s| s.short_label());
                let played_str = key
                    .and_then(|k| app.intel.stats(k))
                    .map_or("None yet".to_owned(), |st| {
                        format!(
                            "{} ({} sessions)",
                            super::intel::format_playtime(st.total_secs),
                            st.sessions
                        )
                    });
                let wipe_str = key
                    .map(|k| super::intel::format_wipe_badge(app.intel.wipe(k), now_unix))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "–".to_owned());
                let mod_summary = if !ent.has_snapshot {
                    "Open Join Review once to cache mod list".to_owned()
                } else if let Some(d) = &diff {
                    let (unique, missing) = if slot_idx == 0 {
                        (d.only_a.len(), d.missing_a.len())
                    } else {
                        (d.only_b.len(), d.missing_b.len())
                    };
                    format!(
                        "{} total · {} shared · {unique} unique · {missing} missing",
                        ent.mod_ids.len(),
                        d.shared.len()
                    )
                } else {
                    format!("{} cached mods", ent.mod_ids.len())
                };
                for (label, val) in [
                    ("Map:", srv.map.clone()),
                    ("Address:", format!("{}:{}", srv.ip, srv.port)),
                    ("Players:", players_str),
                    ("Ping:", ping_str),
                    ("Time:", time_str),
                    ("Played:", played_str),
                    ("Wipe:", wipe_str),
                    ("Mods:", mod_summary),
                ] {
                    text(ui, cx + 12., cy, label, 12.5, MUTED);
                    ui.painter()
                        .with_clip_rect(rect(cx + 82., cy - 11., col_w - 94., 22.))
                        .display_text(
                            pos2(cx + 84., cy),
                            Align2::LEFT_CENTER,
                            &val,
                            FontId::proportional(12.5),
                            TEXT,
                        );
                    cy += 24.;
                }
                if let Some(d) = &diff {
                    let unique = if slot_idx == 0 { &d.only_a } else { &d.only_b };
                    if !unique.is_empty() {
                        cy += 6.;
                        text(ui, cx + 12., cy, "Unique mod IDs:", 12., RED_HOVER);
                        cy += 18.;
                        let list = unique
                            .iter()
                            .take(10)
                            .map(u64::to_string)
                            .collect::<Vec<_>>()
                            .join(", ");
                        text(ui, cx + 12., cy, list, 11.5, MUTED);
                    }
                }
                let btn_label = if slot_idx == 0 { "Join A" } else { "Join B" };
                if button(
                    ui,
                    rect(cx + 12., col_r.bottom() - 42., 116., 30.),
                    btn_label,
                    true,
                ) {
                    join_row = Some(srv.clone());
                }
            }

            let by = r.bottom() - 48.;
            if button(ui, rect(x + 14., by, 96., 34.), "Swap", false) {
                swap = true;
            }
            if button(ui, rect(x + 120., by, 96., 34.), "Clear", false) {
                clear = true;
            }
            if button(ui, rect(r.right() - 108., by, 94., 34.), "Close", false)
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                close = true;
            }
        });

    if swap {
        app.compare_slots.swap(0, 1);
    }
    if clear {
        app.compare_slots = [None, None];
        app.compare_open = false;
    }
    if close {
        app.compare_open = false;
    }
    if let Some(srv) = join_row {
        app.compare_open = false;
        app.begin_join(srv);
    }
}

/// Parallel detail fetch via the custom multi-socket UDP A2S engine.
pub fn kick_detail_fetch(app: &LauncherApp) {
    let mut items = Vec::new();
    for s in app
        .servers
        .iter()
        .filter(|s| s.name.is_none() || !s.query.is_empty())
        .take(64)
    {
        let Ok(ip) = s.ip.parse::<std::net::Ipv4Addr>() else {
            continue;
        };
        let Ok(game) = u16::try_from(s.port) else {
            continue;
        };
        let qport = s
            .query
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
            .or_else(|| game.checked_add(1))
            .unwrap_or(game);
        items.push((u32::from(ip), qport, s.port));
    }
    if items.is_empty() {
        return;
    }
    app.steam.engine.enqueue_details(
        0xDEAD_0000_0000_0001u64.wrapping_add(app.steam.generation),
        items,
        app.tx.clone(),
        Some(app.ui_context.clone()),
    );
}

#[cfg(test)]
mod detail_tests {
    use super::*;
    const REPLY: &[u8] =
        b"\xff\xff\xff\xffI\x11Test server\0Livonia\0dayz\0DayZ\0\x34\x12\x07\x3c\0";
    #[test]
    fn validate_direct_connection() {
        assert_eq!(address("127.0.0.1", ""), Some(("127.0.0.1".into(), 2302)));
        assert_eq!(address("127.0.0.1:4502", "2302").unwrap().1, 4502);
        assert_eq!(
            direct_address("127.0.0.1:2302/27016", ""),
            Some(("127.0.0.1".into(), 2302, Some(27016)))
        );
        assert!(direct_address("127.0.0.1/0", "2302").is_none());
        for bad in [
            "-mod=@foo",
            "127.0.0.1:0",
            "0.0.0.0",
            "127.0.0.1:65536",
            "127.0.0.1 -server",
        ] {
            assert!(address(bad, "2302").is_none())
        }
    }
    #[test]
    fn truncated_fields_never_become_counts() {
        for n in 0..REPLY.len() - 1 {
            assert!(parse_info(&REPLY[..n], 0).is_none());
        }
        assert_eq!(
            parse_info(REPLY, 42),
            Some(("Test server".into(), "Livonia".into(), 7, 60, 42))
        );
    }
    #[test]
    fn local_browser_challenge_round_trip() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let port = server.local_addr().unwrap().port();
        let worker = std::thread::spawn(move || {
            let mut buf = [0; 64];
            let (n, peer) = server.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[..n], b"\xff\xff\xff\xffTSource Engine Query\0");
            server.send_to(b"\xff\xff\xff\xffAABCD", peer).unwrap();
            let (n, reply_peer) = server.recv_from(&mut buf).unwrap();
            assert_eq!(reply_peer, peer);
            assert_eq!(&buf[..n], b"\xff\xff\xff\xffTSource Engine Query\0ABCD");
            server.send_to(REPLY, peer).unwrap();
        });
        let reply = a2s_once("127.0.0.1", port).unwrap();
        worker.join().unwrap();
        assert_eq!(
            (reply.0, reply.1, reply.2, reply.3),
            ("Test server".into(), "Livonia".into(), 7, 60)
        );
    }
}
