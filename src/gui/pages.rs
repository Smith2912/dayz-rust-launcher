use super::typography::DisplayText;
use super::{widgets::*, *};
pub const START_PAGES: [Page; 6] = [
    Page::News,
    Page::Parameters,
    Page::Mods,
    Page::BattlEye,
    Page::Dlc,
    Page::Servers,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NetworkSpeed {
    Safe = 0,
    #[default]
    Fast = 1,
    Ludicrous = 2,
}

impl NetworkSpeed {
    pub fn from_index(i: usize) -> Self {
        match i {
            0 => Self::Safe,
            2 => Self::Ludicrous,
            _ => Self::Fast,
        }
    }
    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AccentTheme {
    #[default]
    DayzRed = 0,
    TacticalOlive = 1,
    FrostlineCyan = 2,
    AmberNight = 3,
}

impl AccentTheme {
    pub fn from_index(i: usize) -> Self {
        match i {
            1 => Self::TacticalOlive,
            2 => Self::FrostlineCyan,
            3 => Self::AmberNight,
            _ => Self::DayzRed,
        }
    }
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn primary(self) -> Color32 {
        match self {
            Self::DayzRed => RED,
            Self::TacticalOlive => Color32::from_rgb(0x6D, 0x8A, 0x3E),
            Self::FrostlineCyan => Color32::from_rgb(0x1E, 0x88, 0xA8),
            Self::AmberNight => Color32::from_rgb(0xC2, 0x7A, 0x1A),
        }
    }
    pub fn hover(self) -> Color32 {
        match self {
            Self::DayzRed => RED_HOVER,
            Self::TacticalOlive => Color32::from_rgb(0x88, 0xAC, 0x4E),
            Self::FrostlineCyan => Color32::from_rgb(0x2F, 0xA8, 0xCC),
            Self::AmberNight => Color32::from_rgb(0xE0, 0x98, 0x2E),
        }
    }
    pub fn border(self) -> Color32 {
        match self {
            Self::DayzRed => Color32::from_rgb(130, 35, 35),
            Self::TacticalOlive => Color32::from_rgb(88, 112, 48),
            Self::FrostlineCyan => Color32::from_rgb(24, 108, 134),
            Self::AmberNight => Color32::from_rgb(148, 92, 22),
        }
    }
    pub fn link(self) -> Color32 {
        match self {
            Self::DayzRed => Color32::from_rgb(0xE0, 0x60, 0x5E),
            Self::TacticalOlive => Color32::from_rgb(0xA4, 0xC6, 0x6C),
            Self::FrostlineCyan => Color32::from_rgb(0x5B, 0xC4, 0xE2),
            Self::AmberNight => Color32::from_rgb(0xEE, 0xB4, 0x54),
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
struct Preferences {
    #[serde(default)]
    auto_subscribe: bool,
    #[serde(default = "default_true")]
    fast_join: bool,
    #[serde(default = "default_true")]
    auto_update: bool,
    #[serde(default)]
    perf_hud: bool,
    #[serde(default)]
    refresh_speed: NetworkSpeed,
    #[serde(default)]
    compact_servers: bool,
    #[serde(default)]
    accent_theme: AccentTheme,
    default_page: usize,
    after_start: usize,
    watched: Vec<String>,
    favorites: Vec<String>,
    steam_links: bool,
    #[serde(default)]
    tray: bool,
    #[serde(default)]
    classic: bool,
    #[serde(default)]
    software: bool,
    #[serde(default)]
    copies: Option<std::path::PathBuf>,
}
fn preferences_path() -> Option<std::path::PathBuf> {
    Some(
        std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("dayz-launcher-rs")
            .join("ui.json"),
    )
}

#[derive(Default)]
pub struct Views {
    pub auto_subscribe: bool,
    pub fast_join: bool,
    pub auto_update: bool,
    pub perf_hud: bool,
    pub refresh_speed: NetworkSpeed,
    pub compact_servers: bool,
    pub accent_theme: AccentTheme,
    pub protocol_status: Option<crate::protocol::RegistrationStatus>,
    pub protocol_error: Option<String>,
    pub options_menu: bool,
    pub mods_options: bool,
    pub more: bool,
    pub save_as: bool,
    pub rename_from: Option<String>,
    pub dragging: Option<usize>,
    pub mod_actions: Option<String>,
    pub delete_preset: Option<String>,
    pub import_open: bool,
    pub unsubscribe: Vec<u64>,
    pub import_path: String,
    pub steam_links: bool,
    pub tray: bool,
    pub classic: bool,
    pub software: bool,
    pub copies: Option<std::path::PathBuf>,
    pub default_page: usize,
    pub after_start: usize,
    pub params: Parameters,
    pub owned: Vec<u64>,
    pub play_menu: bool,
    pub show_log: bool,
    pub watched: Vec<String>,
}
impl Views {
    pub fn pick_folder(&self, title: &str) -> Option<std::path::PathBuf> {
        desktop::folder(title, self.classic)
    }
    pub fn copies_dir(&self) -> std::path::PathBuf {
        self.copies
            .clone()
            .or_else(|| session::path("LocalMods"))
            .unwrap_or_else(|| std::path::PathBuf::from("LocalMods"))
    }
    pub fn new() -> Self {
        let mut view = Self {
            default_page: 2,
            steam_links: true,
            fast_join: true,
            auto_update: true,
            ..Self::default()
        };
        view.owned = serde_json::from_value(json("Misc.json")["SubscribedAppIds"].take())
            .unwrap_or_default();
        view.params.favorites = serde_json::from_value(json("Parameters.json")["favorites"].take())
            .unwrap_or_else(|_| vec!["window".into(), "name".into()]);
        view.watched =
            serde_json::from_value(json("Local.json")["autodetectionDirectories"].take())
                .unwrap_or_default();
        if let Some(p) = preferences_path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Preferences>(&b).ok())
        {
            view.default_page = p.default_page.min(START_PAGES.len() - 1);
            view.after_start = p.after_start.min(2);
            view.watched = p.watched;
            view.params.favorites = p.favorites;
            view.auto_subscribe = p.auto_subscribe;
            view.fast_join = p.fast_join;
            view.auto_update = p.auto_update;
            view.perf_hud = p.perf_hud;
            view.refresh_speed = p.refresh_speed;
            view.compact_servers = p.compact_servers;
            view.accent_theme = p.accent_theme;
            view.steam_links = p.steam_links;
            view.classic = p.classic;
            view.tray = p.tray;
            view.software = p.software;
            view.copies = p.copies;
        }
        view
    }
    fn preferences(&self) -> Preferences {
        Preferences {
            default_page: self.default_page,
            after_start: self.after_start,
            watched: self.watched.clone(),
            favorites: self.params.favorites.clone(),
            auto_subscribe: self.auto_subscribe,
            fast_join: self.fast_join,
            auto_update: self.auto_update,
            perf_hud: self.perf_hud,
            refresh_speed: self.refresh_speed,
            compact_servers: self.compact_servers,
            accent_theme: self.accent_theme,
            steam_links: self.steam_links,
            classic: self.classic,
            tray: self.tray,
            software: self.software,
            copies: self.copies.clone(),
        }
    }
    pub(super) fn save(&self) {
        if let Some(p) = preferences_path() {
            if let Err(e) = session::store(&p, &self.preferences()) {
                tracing::warn!("Could not save launcher preferences: {e}");
            }
        }
    }
}
pub fn tabs(ui: &egui::Ui, app: &mut LauncherApp) {
    match app.page {
        Page::Servers => servers_page::tabs(ui, app),
        Page::Parameters => {
            let all = &mut app.views.params.all;
            if tab(ui, 236., 129., "FAVORITES", !*all) {
                *all = false;
            }
            if tab(ui, 366., 161., "ALL PARAMETERS", *all) {
                *all = true;
            }
        }
        Page::Options => {
            let mods = &mut app.views.mods_options;
            if tab(ui, 236., 203., "LAUNCHER OPTIONS", !*mods) {
                *mods = false;
            }
            if tab(ui, 440., 164., "MODS OPTIONS", *mods) {
                *mods = true;
            }
        }
        Page::BattlEye => {
            tab(ui, 236., 186., "BATTLEYE STATUS", true);
        }
        _ => {
            tab(ui, 236., 119., app.page.label(), true);
        }
    }
}
pub fn overlays(ui: &mut egui::Ui, app: &mut LauncherApp, w: f32, h: f32) {
    if app.views.options_menu {
        let r = rect(w - 216., 33., 216., 302.);
        let game = format!("Game:       {}", app.game_version);
        let version = format!("Launcher:  {} (Rust)", env!("CARGO_PKG_VERSION"));
        if let Some(i) = menu(
            ui,
            "options_menu",
            r,
            &[
                "Launcher Options",
                "Feedback  ↗",
                "Support  ↗",
                "Bohemia Interactive  ↗",
                "DayZ  ↗",
                "Steam Workshop  ↗",
                &game,
                &version,
            ],
        ) {
            if i == 0 {
                app.page = Page::Options;
                app.views.mods_options = false;
            } else if i <= 5 {
                ui.ctx().open_url(egui::OpenUrl::new_tab(
                    [
                        "https://report.bistudio.com/projects/dayz",
                        "https://support.bohemia.net/dayz",
                        "https://www.bohemia.net/",
                        "https://dayz.com",
                        "https://steamcommunity.com/app/221100/workshop/",
                    ][i - 1],
                ));
            }
            app.views.options_menu = false;
        }
        if dismissed(ui, r.union(rect(w - 220., 0., 104., 32.))) {
            app.views.options_menu = false;
        }
    }
    if app.views.play_menu {
        let r = rect(20., h - 159., 212., 76.);
        if let Some(idx) = menu(
            ui,
            "play_menu",
            r,
            &["Play without mods", "Local Test Server / Practice…"],
        ) {
            app.views.play_menu = false;
            if idx == 0 {
                if !app.running {
                    app.launch(false);
                }
            } else {
                app.open_local_server_modal();
            }
        }
        if dismissed(ui, r.union(rect(188., h - 83., 32., 60.))) {
            app.views.play_menu = false;
        }
    }
    if app.views.show_log {
        let mut analyze_now = false;
        egui::Window::new("Launcher log")
            .open(&mut app.views.show_log)
            .show(ui.ctx(), |ui| {
                if ui.button("Analyze Last Crash / Kick").clicked() {
                    analyze_now = true;
                }
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for line in &app.log {
                        ui.monospace(line);
                    }
                });
            });
        if analyze_now {
            app.run_diagnostics(None, false);
        }
    }
    if let Some(diag) = app.diagnosis.clone() {
        let mut close = false;
        let mut repair_id = None;
        let mut open_dir = None;
        let mut rejoin_server = None;
        egui::Area::new(egui::Id::new("diagnostic-modal"))
            .fixed_pos(pos2(0., 0.))
            .movable(false)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                let (screen, _) = ui.allocate_exact_size(vec2(w, h), Sense::click());
                shade(ui, screen, 185);
                let box_w = 640.0_f32.min((w - 40.).max(360.));
                let box_h = 370.0_f32.min((h - 60.).max(260.));
                let r = Rect::from_center_size(screen.center(), vec2(box_w, box_h));
                let x = r.left();
                let y = r.top();
                ui.painter().rect_filled(r, 0., Color32::from_gray(17));
                let accent = match diag.severity {
                    crate::diagnostics::Severity::Error => RED_HOVER,
                    crate::diagnostics::Severity::Warning => Color32::from_rgb(0xE0, 0xA8, 0x2E),
                    crate::diagnostics::Severity::Info => Color32::from_rgb(0x00, 0xD0, 0x84),
                };
                border(ui, r, accent);
                ui.painter()
                    .rect_filled(rect(x, y, box_w, 38.), 0., Color32::from_gray(28));
                ui.painter().rect_filled(rect(x, y, 4., 38.), 0., accent);
                text(ui, x + 16., y + 19., &diag.title, 16., WHITE);
                if hit(ui, rect(r.right() - 36., y, 36., 38.), "diag-close").clicked() {
                    close = true;
                }
                for dir in [-1., 1.] {
                    let c = pos2(r.right() - 18., y + 19.);
                    ui.painter().line_segment(
                        [c + vec2(-5., -5. * dir), c + vec2(5., 5. * dir)],
                        Stroke::new(2.0_f32, WHITE),
                    );
                }
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = box_w - 32.;
                job.append(
                    &diag.summary,
                    0.,
                    egui::text::TextFormat {
                        font_id: FontId::proportional(14.),
                        color: TEXT,
                        line_height: Some(18.),
                        ..Default::default()
                    },
                );
                let galley = ui.painter().layout_job(job);
                let summary_h = galley.size().y;
                ui.painter().galley(pos2(x + 16., y + 52.), galley, TEXT);
                let mut cy = y + 52. + summary_h + 12.;
                if let Some(m) = &diag.culprit_mod {
                    let badge_r = rect(x + 16., cy, box_w - 32., 28.);
                    ui.painter()
                        .rect_filled(badge_r, 0., Color32::from_rgb(0x36, 0x10, 0x10));
                    border(ui, badge_r, RED);
                    let label = match m.steam_id {
                        Some(id) => format!("Likely mod: {} (Workshop {id})", m.name),
                        None => format!("Likely mod: {}", m.name),
                    };
                    text(ui, x + 26., badge_r.center().y, label, 13.5, WHITE);
                    cy += 38.;
                }
                let log_h = (r.bottom() - 62. - cy).max(70.);
                let log_r = rect(x + 16., cy, box_w - 32., log_h);
                ui.painter().rect_filled(log_r, 0., Color32::from_gray(10));
                border(ui, log_r, LINE);
                let mut log_ui = ui.child_ui_with_id_source(
                    log_r.shrink(8.),
                    egui::Layout::top_down(egui::Align::Min),
                    "diag-details",
                );
                egui::ScrollArea::vertical()
                    .id_source("diag-details-scroll")
                    .auto_shrink([false, false])
                    .show(&mut log_ui, |ui| {
                        if diag.details.is_empty() {
                            ui.label(
                                egui::RichText::new("No matching error lines found.")
                                    .color(MUTED)
                                    .size(13.),
                            );
                        } else {
                            for line in &diag.details {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(line)
                                            .monospace()
                                            .color(TEXT)
                                            .size(11.5),
                                    )
                                    .wrap(true),
                                );
                            }
                        }
                    });
                let by = r.bottom() - 48.;
                let mut bx = x + 16.;
                if let Some(id) = diag.culprit_mod.as_ref().and_then(|m| m.steam_id) {
                    if button(ui, rect(bx, by, 162., 34.), "Verify & Repair Mod", true) {
                        repair_id = Some(id);
                    }
                    bx += 170.;
                }
                if !app.running {
                    if let Some(srv) = app.last_launched_server.clone() {
                        if button(ui, rect(bx, by, 118., 34.), "Rejoin Server", repair_id.is_none()) {
                            rejoin_server = Some(srv);
                        }
                        bx += 126.;
                    }
                }
                if let Some(dir) = diag.logs_dir.clone() {
                    if button(ui, rect(bx, by, 100., 34.), "Open Logs", false) {
                        open_dir = Some(dir);
                    }
                    bx += 108.;
                }
                if button(ui, rect(bx, by, 86., 34.), "Copy", false) {
                    ui.ctx().output_mut(|o| o.copied_text = diag.plain_summary());
                }
                if button(ui, rect(r.right() - 100., by, 86., 34.), "Dismiss", false)
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    close = true;
                }
            });
        if let Some(srv) = rejoin_server {
            app.diagnosis = None;
            app.page = Page::Servers;
            app.begin_join(srv);
            return;
        }
        if let Some(dir) = open_dir {
            if let Err(e) = crate::winproc::open_folder_in_explorer(&dir) {
                app.fail(e);
            }
        }
        if let Some(id) = repair_id {
            match app.steam.download(id) {
                Ok(()) => {
                    app.push_log(format!("Requested Steam repair/download for Workshop item {id}."));
                    close = true;
                }
                Err(e) => {
                    app.fail(e);
                }
            }
        }
        if close {
            app.diagnosis = None;
        }
    }
    if app.config_modal_open {
        dayz_config_modal(ui, app, w, h);
    }
    if app.local_server_open {
        local_server_modal(ui, app, w, h);
    }
}

fn local_server_modal(ui: &mut egui::Ui, app: &mut LauncherApp, w: f32, h: f32) {
    let mut close = false;
    let mut start = false;
    let mut stop = false;
    let mut join = false;
    let mut open_mod_graph = false;
    let mut open_sandbox = false;
    let mut analyze_logs = false;
    let mut reset_sandbox = false;

    let is_running = !matches!(app.local_server_state, LocalServerState::Idle);
    let is_ready = matches!(app.local_server_state, LocalServerState::Ready { .. });
    let srv_found = app.local_server_dir.is_some();

    egui::Area::new(egui::Id::new("local-server-modal"))
        .fixed_pos(pos2(0., 0.))
        .movable(false)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            let (screen, _) = ui.allocate_exact_size(vec2(w, h), Sense::click());
            shade(ui, screen, 185);
            let box_w = 760.0_f32.min((w - 40.).max(540.));
            let box_h = 550.0_f32.min((h - 48.).max(400.));
            let r = Rect::from_center_size(screen.center(), vec2(box_w, box_h));
            let x = r.left();
            let y = r.top();
            ui.painter().rect_filled(r, 0., Color32::from_gray(17));
            border(ui, r, accent());
            ui.painter()
                .rect_filled(rect(x, y, box_w, 40.), 0., Color32::from_gray(26));
            ui.painter().rect_filled(rect(x, y, 4., 40.), 0., accent());
            text(
                ui,
                x + 16.,
                y + 20.,
                "Local Test Server / Offline Practice Mode",
                16.,
                WHITE,
            );
            if hit(ui, rect(r.right() - 38., y, 38., 40.), "ls-close").clicked() {
                close = true;
            }
            for dir in [-1., 1.] {
                let c = pos2(r.right() - 19., y + 20.);
                ui.painter().line_segment(
                    [c + vec2(-5., -5. * dir), c + vec2(5., 5. * dir)],
                    Stroke::new(2.0_f32, WHITE),
                );
            }

            let mut cy = y + 50.;
            // Server installation & live status bar
            let status_r = rect(x + 16., cy, box_w - 32., 34.);
            let (s_bg, s_br, s_msg, s_fg) = match app.local_server_state {
                LocalServerState::Ready { pid, port, .. } => (
                    Color32::from_rgb(0x11, 0x3A, 0x29),
                    Color32::from_rgb(0x00, 0xD0, 0x84),
                    format!("Server Ready · 127.0.0.1:{port} (PID {pid})"),
                    Color32::from_rgb(0x88, 0xFF, 0xCC),
                ),
                LocalServerState::Starting { pid, port, started, .. } => (
                    Color32::from_rgb(0x52, 0x34, 0x0A),
                    Color32::from_rgb(0xE0, 0xA8, 0x2E),
                    format!(
                        "Starting DayZServer on :{port} (PID {pid}, {}s)…",
                        started.elapsed().as_secs()
                    ),
                    Color32::from_rgb(0xFF, 0xD6, 0x85),
                ),
                LocalServerState::Idle => {
                    if let Some(dir) = &app.local_server_dir {
                        (
                            Color32::from_gray(26),
                            LINE,
                            format!(
                                "Found DayZServer_x64.exe ({} missions) · isolated sandbox",
                                app.local_server_missions.len()
                            ),
                            if dir.exists() { TEXT } else { MUTED },
                        )
                    } else {
                        (
                            Color32::from_rgb(0x42, 0x10, 0x10),
                            RED_HOVER,
                            "DayZServer_x64.exe not installed. Install DayZ Server (App 223350) in Steam.".to_owned(),
                            Color32::from_rgb(0xFF, 0x9E, 0x9E),
                        )
                    }
                }
            };
            ui.painter().rect_filled(status_r, 0., s_bg);
            border(ui, status_r, s_br);
            text(ui, status_r.left() + 10., status_r.center().y, s_msg, 12.5, s_fg);
            if !srv_found && button(ui, rect(status_r.right() - 150., status_r.top() + 4., 142., 26.), "Install in Steam ↗", true) {
                ui.ctx().open_url(egui::OpenUrl::new_tab("steam://install/223350"));
            }
            cy += 42.;

            // Mod Graph Pre-Check banner
            let issue_count = app.mod_graph_report.issues.len();
            let enabled_mods = app.mod_list.iter().filter(|m| m.enabled).count();
            if app.local_server_cfg.use_active_mods && enabled_mods > 0 {
                let mg_r = rect(x + 16., cy, box_w - 32., 30.);
                let (mbg, mbr, mtxt, mfg) = if issue_count == 0 {
                    (
                        Color32::from_rgb(0x11, 0x2A, 0x22),
                        Color32::from_rgb(0x00, 0xB0, 0x70),
                        format!("Mod Pre-Check OK · {enabled_mods} active mod(s) will load in exact order"),
                        Color32::from_rgb(0x88, 0xFF, 0xCC),
                    )
                } else {
                    (
                        Color32::from_rgb(0x46, 0x2E, 0x0A),
                        Color32::from_rgb(0xE0, 0xA8, 0x2E),
                        format!("Mod Pre-Check: {issue_count} dependency/order/conflict issue(s) found"),
                        Color32::from_rgb(0xFF, 0xD6, 0x85),
                    )
                };
                ui.painter().rect_filled(mg_r, 0., mbg);
                border(ui, mg_r, mbr);
                text(ui, mg_r.left() + 10., mg_r.center().y, mtxt, 12.5, mfg);
                if button(ui, rect(mg_r.right() - 128., mg_r.top() + 3., 120., 24.), "Open Mod Graph", false) {
                    open_mod_graph = true;
                }
                cy += 38.;
            }

            if let Some((msg, is_err)) = &app.local_server_notice {
                let nr = rect(x + 16., cy, box_w - 32., 26.);
                ui.painter().rect_filled(
                    nr,
                    0.,
                    if *is_err {
                        Color32::from_rgb(0x42, 0x10, 0x10)
                    } else {
                        Color32::from_rgb(0x11, 0x3A, 0x29)
                    },
                );
                border(
                    ui,
                    nr,
                    if *is_err {
                        RED_HOVER
                    } else {
                        Color32::from_rgb(0x00, 0xD0, 0x84)
                    },
                );
                text(
                    ui,
                    nr.left() + 10.,
                    nr.center().y,
                    msg,
                    12.,
                    if *is_err {
                        Color32::from_rgb(0xFF, 0x9E, 0x9E)
                    } else {
                        Color32::from_rgb(0x88, 0xFF, 0xCC)
                    },
                );
                cy += 34.;
            }

            let body_r = rect(x + 16., cy, box_w - 32., r.bottom() - cy - 58.);
            ui.painter().rect_filled(body_r, 0., Color32::from_gray(12));
            border(ui, body_r, LINE);
            let mut child = ui.child_ui_with_id_source(
                body_r.shrink(14.),
                egui::Layout::top_down(egui::Align::Min),
                "ls-settings-body",
            );
            egui::ScrollArea::vertical()
                .id_source("ls-settings-scroll")
                .auto_shrink([false, false])
                .show(&mut child, |ui| {
                    let c = &mut app.local_server_cfg;
                    let enabled = !is_running;
                    ui.add_enabled_ui(enabled, |ui| {
                        egui::Grid::new("ls-settings-grid")
                            .num_columns(2)
                            .spacing([24., 10.])
                            .show(ui, |ui| {
                                ui.label("Mission / Map:");
                                if app.local_server_missions.is_empty() {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut c.mission)
                                            .desired_width(280.),
                                    );
                                } else {
                                    let current_label = app
                                        .local_server_missions
                                        .iter()
                                        .find(|m| m.folder == c.mission)
                                        .map(|m| m.label.as_str())
                                        .unwrap_or(&c.mission);
                                    egui::ComboBox::from_id_source("ls-mission-combo")
                                        .width(280.)
                                        .selected_text(current_label)
                                        .show_ui(ui, |ui| {
                                            for m in &app.local_server_missions {
                                                ui.selectable_value(
                                                    &mut c.mission,
                                                    m.folder.clone(),
                                                    &m.label,
                                                );
                                            }
                                        });
                                }
                                ui.end_row();

                                ui.label("Server Name:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut c.hostname).desired_width(280.),
                                );
                                ui.end_row();

                                ui.label("Game Port (Query auto):");
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut c.port)
                                            .clamp_range(1024..=65530),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "query :{}",
                                            c.query_port()
                                        ))
                                        .color(MUTED)
                                        .size(12.),
                                    );
                                });
                                ui.end_row();

                                ui.label("Max Players:");
                                ui.add(egui::Slider::new(&mut c.max_players, 1..=10));
                                ui.end_row();

                                ui.label("Starting Time:");
                                let mut tidx = c.time_preset.index();
                                egui::ComboBox::from_id_source("ls-time-combo")
                                    .width(220.)
                                    .selected_text(
                                        ["Daytime (10:00)", "Dawn (06:00)", "Night (23:00)", "System Time"][tidx],
                                    )
                                    .show_ui(ui, |ui| {
                                        for (i, lbl) in [
                                            "Daytime (10:00)",
                                            "Dawn (06:00)",
                                            "Night (23:00)",
                                            "System Time",
                                        ]
                                        .iter()
                                        .enumerate()
                                        {
                                            ui.selectable_value(&mut tidx, i, *lbl);
                                        }
                                    });
                                c.time_preset = crate::local_server::TimePreset::from_index(tidx);
                                ui.end_row();

                                ui.label("Time Acceleration:");
                                ui.add(egui::Slider::new(&mut c.time_accel, 1..=24).suffix("x"));
                                ui.end_row();
                            });

                        ui.add_space(10.);
                        ui.checkbox(
                            &mut c.use_active_mods,
                            format!("Load active Mods selection ({enabled_mods} enabled) in exact order"),
                        );
                        ui.checkbox(
                            &mut c.first_person_only,
                            "First-person only (disable 3rd-person camera)",
                        );
                        ui.checkbox(
                            &mut c.disable_battleye,
                            "Disable BattlEye for local testing (recommended for offline practice)",
                        );
                        ui.checkbox(
                            &mut c.auto_join,
                            "Automatically join 127.0.0.1 when server finishes booting",
                        );
                    });

                    ui.add_space(10.);
                    ui.label(
                        egui::RichText::new(
                            "Runs strictly inside %LOCALAPPDATA%\\dayz-launcher-rs\\local-server-v1. Never modifies your Steam DayZServer files or public server preset.",
                        )
                        .color(MUTED)
                        .size(11.5),
                    );
                });

            // Bottom action bar
            let by = r.bottom() - 46.;
            if is_running {
                if button(ui, rect(x + 16., by, 120., 34.), "Stop Server", true) {
                    stop = true;
                }
                if button(
                    ui,
                    rect(x + 144., by, 146., 34.),
                    if is_ready {
                        "Join Local Server"
                    } else {
                        "Join Now…"
                    },
                    is_ready,
                ) {
                    join = true;
                }
            } else if srv_found {
                if button(
                    ui,
                    rect(x + 16., by, 178., 34.),
                    if app.local_server_cfg.auto_join {
                        "Start & Join Server"
                    } else {
                        "Start Local Server"
                    },
                    true,
                ) {
                    start = true;
                }
            } else {
                let dr = rect(x + 16., by, 178., 34.);
                ui.painter().rect_filled(dr, 0., Color32::from_gray(30));
                border(ui, dr, LINE);
                ui.painter().display_text(
                    dr.center(),
                    Align2::CENTER_CENTER,
                    "Start Local Server",
                    FontId::proportional(13.5),
                    MUTED,
                );
            }

            let mut rx = if is_running { x + 298. } else { x + 202. };
            if button(ui, rect(rx, by, 114., 34.), "Analyze Logs", false) {
                analyze_logs = true;
            }
            rx += 122.;
            if button(ui, rect(rx, by, 118., 34.), "Open Sandbox", false) {
                open_sandbox = true;
            }
            rx += 126.;
            if !is_running {
                let r_lbl = if app.local_server_reset_confirm {
                    "Confirm Reset"
                } else {
                    "Reset World"
                };
                if button(
                    ui,
                    rect(rx, by, 110., 34.),
                    r_lbl,
                    app.local_server_reset_confirm,
                ) {
                    if app.local_server_reset_confirm {
                        reset_sandbox = true;
                    } else {
                        app.local_server_reset_confirm = true;
                    }
                }
            }
            if button(ui, rect(r.right() - 96., by, 80., 34.), "Close", false)
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                close = true;
            }
        });

    if open_mod_graph {
        app.local_server_open = false;
        app.page = Page::Mods;
        app.mod_graph_notice = None;
        app.recompute_mod_graph();
        if !app.offline() {
            app.trigger_mod_graph_scan();
        }
        app.mod_graph_open = true;
    }
    if start {
        app.local_server_reset_confirm = false;
        app.start_local_server();
    }
    if stop {
        app.stop_local_server(false);
    }
    if join {
        app.join_local_server();
    }
    if analyze_logs {
        app.analyze_local_server_logs(None);
    }
    if open_sandbox {
        if let Some(dir) = crate::local_server::sandbox_root() {
            if let Err(e) = std::fs::create_dir_all(&dir)
                .map_err(|e| e.to_string())
                .and_then(|_| crate::winproc::open_folder_in_explorer(&dir))
            {
                app.fail(e);
            }
        }
    }
    if reset_sandbox {
        app.local_server_reset_confirm = false;
        if let Some(dir) = crate::local_server::sandbox_root() {
            match crate::local_server::reset_sandbox(&dir) {
                Ok(()) => {
                    app.local_server_notice = Some((
                        "Sandbox world & logs reset (settings kept).".into(),
                        false,
                    ));
                }
                Err(e) => app.local_server_notice = Some((e.to_string(), true)),
            }
        }
    }
    if close {
        app.local_server_open = false;
        app.local_server_reset_confirm = false;
    }
}

fn dayz_config_modal(ui: &mut egui::Ui, app: &mut LauncherApp, w: f32, h: f32) {
    let mut close = false;
    let mut reload = false;
    let mut open_docs = false;
    let mut apply_now = false;
    let mut save_snap = false;
    let mut restore_id: Option<String> = None;
    let mut delete_id: Option<String> = None;

    egui::Area::new(egui::Id::new("dayz-config-modal"))
        .fixed_pos(pos2(0., 0.))
        .movable(false)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            let (screen, _) = ui.allocate_exact_size(vec2(w, h), Sense::click());
            shade(ui, screen, 185);
            let box_w = 760.0_f32.min((w - 40.).max(520.));
            let box_h = 540.0_f32.min((h - 48.).max(380.));
            let r = Rect::from_center_size(screen.center(), vec2(box_w, box_h));
            let x = r.left();
            let y = r.top();
            ui.painter().rect_filled(r, 0., Color32::from_gray(17));
            border(ui, r, accent());
            ui.painter()
                .rect_filled(rect(x, y, box_w, 40.), 0., Color32::from_gray(26));
            ui.painter().rect_filled(rect(x, y, 4., 40.), 0., accent());
            text(ui, x + 16., y + 20., "DayZ Config, Keybinds & FPS Tweaker", 16., WHITE);
            if hit(ui, rect(r.right() - 38., y, 38., 40.), "cfg-close").clicked() {
                close = true;
            }
            for dir in [-1., 1.] {
                let c = pos2(r.right() - 19., y + 20.);
                ui.painter().line_segment(
                    [c + vec2(-5., -5. * dir), c + vec2(5., 5. * dir)],
                    Stroke::new(2.0_f32, WHITE),
                );
            }

            let tab_y = y + 48.;
            if button(ui, rect(x + 16., tab_y, 178., 30.), "Visual FPS Tweaker", app.config_modal_tab == 0) {
                app.config_modal_tab = 0;
            }
            if button(ui, rect(x + 202., tab_y, 214., 30.), "Config & Keybind Snapshots", app.config_modal_tab == 1) {
                app.config_modal_tab = 1;
            }
            if button(ui, rect(r.right() - 194., tab_y, 82., 30.), "Reload", false) {
                reload = true;
            }
            if button(ui, rect(r.right() - 104., tab_y, 88., 30.), "Open Folder", false) {
                open_docs = true;
            }

            if app.running {
                let warn_r = rect(x + 16., tab_y + 38., box_w - 32., 26.);
                ui.painter()
                    .rect_filled(warn_r, 0., Color32::from_rgb(0x4A, 0x2A, 0x0A));
                border(ui, warn_r, Color32::from_rgb(0xE0, 0xA8, 0x2E));
                text(
                    ui,
                    warn_r.left() + 10.,
                    warn_r.center().y,
                    "Close DayZ before applying or restoring config changes.",
                    12.5,
                    Color32::from_rgb(0xFF, 0xD6, 0x85),
                );
            } else if let Some((msg, is_err)) = &app.config_notice {
                let nr = rect(x + 16., tab_y + 38., box_w - 32., 26.);
                ui.painter().rect_filled(
                    nr,
                    0.,
                    if *is_err {
                        Color32::from_rgb(0x42, 0x10, 0x10)
                    } else {
                        Color32::from_rgb(0x11, 0x3A, 0x29)
                    },
                );
                border(
                    ui,
                    nr,
                    if *is_err {
                        RED_HOVER
                    } else {
                        Color32::from_rgb(0x00, 0xD0, 0x84)
                    },
                );
                text(
                    ui,
                    nr.left() + 10.,
                    nr.center().y,
                    msg,
                    12.5,
                    if *is_err {
                        Color32::from_rgb(0xFF, 0x9E, 0x9E)
                    } else {
                        Color32::from_rgb(0x88, 0xFF, 0xCC)
                    },
                );
            }

            let body_top = tab_y + 74.;
            let body_r = rect(x + 16., body_top, box_w - 32., r.bottom() - body_top - 58.);
            ui.painter().rect_filled(body_r, 0., Color32::from_gray(12));
            border(ui, body_r, LINE);

            if app.config_modal_tab == 0 {
                let mut child = ui.child_ui_with_id_source(
                    body_r.shrink(12.),
                    egui::Layout::top_down(egui::Align::Min),
                    "cfg-visual-body",
                );
                egui::ScrollArea::vertical()
                    .id_source("cfg-visual-scroll")
                    .auto_shrink([false, false])
                    .show(&mut child, |ui| {
                        let source_info = match &app.config_loaded_info {
                            Some(info) => format!(
                                "Editing: {} · DayZ.cfg: {}",
                                info.profile_file.as_deref().unwrap_or("not found"),
                                if info.has_dayz_cfg { "found" } else { "missing" }
                            ),
                            None => "No DayZ.cfg or profile loaded (showing defaults)".to_owned(),
                        };
                        ui.label(egui::RichText::new(source_info).color(MUTED).size(12.5));
                        ui.add_space(6.);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Presets:").color(WHITE).size(13.));
                            if ui.button("Competitive FPS").clicked() {
                                app.config_visual
                                    .apply_preset(crate::dayz_config::VisualPreset::CompetitiveFps);
                            }
                            if ui.button("Balanced").clicked() {
                                app.config_visual
                                    .apply_preset(crate::dayz_config::VisualPreset::Balanced);
                            }
                            if ui.button("High Quality").clicked() {
                                app.config_visual
                                    .apply_preset(crate::dayz_config::VisualPreset::HighQuality);
                            }
                        });
                        ui.add_space(8.);
                        let c = &mut app.config_visual;
                        egui::Grid::new("cfg-visual-grid")
                            .num_columns(2)
                            .spacing([20., 8.])
                            .show(ui, |ui| {
                                ui.label("View distance (viewDistance):");
                                ui.add(egui::Slider::new(&mut c.view_distance, 800..=4000).suffix(" m"));
                                ui.end_row();

                                ui.label("Object view distance (preferredObjectViewDistance):");
                                ui.add(egui::Slider::new(&mut c.object_view_distance, 600..=3000).suffix(" m"));
                                ui.end_row();

                                ui.label("Scene complexity (sceneComplexity):");
                                ui.add(egui::Slider::new(&mut c.scene_complexity, 150_000..=1_500_000));
                                ui.end_row();

                                ui.label("Shadow draw distance (shadowZDistance):");
                                ui.add(egui::Slider::new(&mut c.shadow_z_distance, 50..=250).suffix(" m"));
                                ui.end_row();

                                let hfov = crate::dayz_config::horiz_fov_16_9(c.fov_deg);
                                ui.label(format!("Vertical FOV (~{hfov:.0}° H on 16:9):"));
                                ui.add(egui::Slider::new(&mut c.fov_deg, 45.0..=85.0).suffix("°"));
                                ui.end_row();

                                ui.label("Head bob (headBob):");
                                ui.add(egui::Slider::new(&mut c.head_bob, 0.0..=1.0).fixed_decimals(2));
                                ui.end_row();

                                ui.label("Mouse smoothing (mouseSmoothing):");
                                ui.add(egui::Slider::new(&mut c.mouse_smoothing, 0..=100));
                                ui.end_row();

                                ui.label("VSync (DayZ.cfg):");
                                ui.checkbox(&mut c.vsync, "Enable VSync");
                                ui.end_row();

                                ui.label("PostFX quality (0=Off, 3=High):");
                                ui.add(egui::Slider::new(&mut c.post_fx, 0..=3));
                                ui.end_row();

                                ui.label("FXAA anti-aliasing (0=Off, 4=Max):");
                                ui.add(egui::Slider::new(&mut c.fxaa, 0..=4));
                                ui.end_row();
                            });
                        ui.add_space(6.);
                        ui.label(
                            egui::RichText::new(
                                "Applying automatically backs up your original and previous files first. Untouched lines, resolution, and player name stay intact.",
                            )
                            .color(MUTED)
                            .size(11.5),
                        );
                    });
            } else {
                let mut child = ui.child_ui_with_id_source(
                    body_r.shrink(12.),
                    egui::Layout::top_down(egui::Align::Min),
                    "cfg-snap-body",
                );
                child.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.config_snapshot_name)
                            .hint_text("Snapshot name (e.g. Pre-1.31 Keybinds)")
                            .desired_width(340.),
                    );
                    if ui.button("Save Snapshot").clicked() {
                        save_snap = true;
                    }
                });
                child.add_space(8.);
                child.label(
                    egui::RichText::new(
                        "Saves DayZ.cfg, *_settings.DayZProfile, and *.dayz_preset_*.xml keybinds. Excludes logs and character saves.",
                    )
                    .color(MUTED)
                    .size(11.5),
                );
                child.add_space(8.);
                egui::ScrollArea::vertical()
                    .id_source("cfg-snap-scroll")
                    .auto_shrink([false, false])
                    .show(&mut child, |ui| {
                        if app.config_snapshots.is_empty() {
                            ui.label(egui::RichText::new("No snapshots saved yet.").color(MUTED));
                        }
                        for snap in app.config_snapshots.clone() {
                            ui.horizontal(|ui| {
                                let badge = if snap.auto_backup { "[Auto] " } else { "" };
                                ui.label(
                                    egui::RichText::new(format!("{badge}{}", snap.name))
                                        .color(WHITE)
                                        .size(13.),
                                );
                                ui.label(
                                    egui::RichText::new(format!("({} files)", snap.files.len()))
                                        .color(MUTED)
                                        .size(11.5),
                                );
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if !snap.auto_backup && ui.button("Delete").clicked() {
                                        delete_id = Some(snap.id.clone());
                                    }
                                    let confirming = app.config_restore_confirm.as_deref() == Some(snap.id.as_str());
                                    let label = if confirming { "Confirm Restore" } else { "Restore" };
                                    if ui
                                        .add_enabled(!app.running, egui::Button::new(label))
                                        .clicked()
                                    {
                                        if confirming {
                                            restore_id = Some(snap.id.clone());
                                        } else {
                                            app.config_restore_confirm = Some(snap.id.clone());
                                        }
                                    }
                                });
                            });
                            ui.separator();
                        }
                    });
            }

            let by = r.bottom() - 46.;
            if app.config_modal_tab == 0 {
                let can_apply = !app.running && app.config_loaded_info.is_some();
                if can_apply {
                    if button(ui, rect(x + 16., by, 232., 34.), "Save & Apply (Auto-Backs Up)", true) {
                        apply_now = true;
                    }
                } else {
                    let dr = rect(x + 16., by, 232., 34.);
                    ui.painter().rect_filled(dr, 0., Color32::from_gray(30));
                    border(ui, dr, LINE);
                    ui.painter().display_text(
                        dr.center(),
                        Align2::CENTER_CENTER,
                        "Save & Apply (Auto-Backs Up)",
                        FontId::proportional(13.),
                        MUTED,
                    );
                }
            }
            if button(ui, rect(r.right() - 104., by, 88., 34.), "Close", false)
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                close = true;
            }
        });

    if open_docs {
        if let Some(docs) = crate::dayz_config::dayz_docs_dir() {
            if let Err(e) = crate::winproc::open_folder_in_explorer(&docs) {
                app.fail(e);
            }
        }
    }
    if reload {
        app.config_notice = None;
        app.config_restore_confirm = None;
        app.reload_config_modal();
    }
    if apply_now && !app.running {
        if let (Some(docs), Some(snaps)) = (
            crate::dayz_config::dayz_docs_dir(),
            crate::dayz_config::snapshots_root(),
        ) {
            match crate::dayz_config::apply_visual_config(&docs, &snaps, &app.config_visual) {
                Ok(files) => {
                    app.config_snapshots = crate::dayz_config::list_snapshots(&snaps);
                    app.config_notice = Some((
                        format!("Saved {} (auto-backup created).", files.join(", ")),
                        false,
                    ));
                }
                Err(e) => {
                    app.config_notice = Some((e.to_string(), true));
                }
            }
        }
    }
    if save_snap {
        if let (Some(docs), Some(snaps)) = (
            crate::dayz_config::dayz_docs_dir(),
            crate::dayz_config::snapshots_root(),
        ) {
            match crate::dayz_config::save_snapshot(&docs, &snaps, &app.config_snapshot_name, false)
            {
                Ok(info) => {
                    app.config_snapshot_name.clear();
                    app.config_snapshots = crate::dayz_config::list_snapshots(&snaps);
                    app.config_notice = Some((
                        format!("Saved snapshot \"{}\" ({} files).", info.name, info.files.len()),
                        false,
                    ));
                }
                Err(e) => app.config_notice = Some((e.to_string(), true)),
            }
        }
    }
    if let Some(id) = restore_id {
        app.config_restore_confirm = None;
        if let (Some(docs), Some(snaps)) = (
            crate::dayz_config::dayz_docs_dir(),
            crate::dayz_config::snapshots_root(),
        ) {
            match crate::dayz_config::restore_snapshot(&docs, &snaps, &id) {
                Ok(n) => {
                    app.reload_config_modal();
                    app.config_notice = Some((
                        format!("Restored {n} config files (previous state auto-backed up)."),
                        false,
                    ));
                }
                Err(e) => app.config_notice = Some((e.to_string(), true)),
            }
        }
    }
    if let Some(id) = delete_id {
        if let Some(snaps) = crate::dayz_config::snapshots_root() {
            match crate::dayz_config::delete_snapshot(&snaps, &id) {
                Ok(()) => {
                    app.config_snapshots = crate::dayz_config::list_snapshots(&snaps);
                    app.config_notice = Some(("Deleted snapshot.".into(), false));
                }
                Err(e) => app.config_notice = Some((e.to_string(), true)),
            }
        }
    }
    if close {
        app.config_modal_open = false;
        app.config_restore_confirm = None;
    }
}
pub fn battleye(ui: &mut egui::Ui, app: &mut LauncherApp) {
    text(ui,256.,142.,"BattlEye is an anti-cheat software preventing the use of cheats when playing the multiplayer game.",14.,TEXT);
    text(
        ui,
        256.,
        169.,
        "Enabling the BattlEye might be required by some multiplayer servers.",
        14.,
        TEXT,
    );
    check(
        ui,
        258.,
        203.,
        "Enable BattlEye anti-cheat software",
        &mut app.use_be,
        "be",
    );
    link(
        ui,
        256.,
        239.,
        "Read BattlEye FAQ",
        "https://www.battleye.com/support/faq/",
    );
    link(
        ui,
        256.,
        261.,
        "Contact BattlEye Support",
        "https://www.battleye.com/support/",
    );
    text(ui, 256., 308., "BattlEye Log Messages", 16., accent_link());
    let right = ui.max_rect().right();
    if button(
        ui,
        rect((right - 220.).max(450.), 294., 200., 28.),
        "Analyze Last Crash / Kick",
        false,
    ) {
        app.run_diagnostics(None, false);
    }
    let mut y = 347.;
    for msg in app
        .log
        .iter()
        .filter(|line| line.starts_with("BE"))
        .rev()
        .take(8)
    {
        text(ui, 256., y, msg, 14., MUTED);
        y += 19.;
    }
    if y == 347. {
        text(
            ui,
            256.,
            347.,
            "There is nothing to report at this time",
            14.,
            Color32::from_gray(105),
        );
        text(
            ui,
            256.,
            364.,
            "BattlEye messages will be displayed here",
            14.,
            Color32::from_gray(105),
        );
    }
}

pub fn dlc(ui: &mut egui::Ui, app: &LauncherApp) {
    let bar = toolbar(ui);
    icon(
        ui,
        "Steam Workshop",
        crate::gui::art::get("toolbar_button_addsteammod.png"),
        rect(242., 126., 28., 28.),
        WHITE,
    );
    text(ui, 276., 140., "Steam Store", 14., WHITE);
    if hit(ui, rect(bar.left(), 120., 130., 40.), "store").clicked() {
        steam_link(ui, app, "https://store.steampowered.com/dlc/221100/");
    }
    let entries:[(u64,&str,&[u8],&str);3]=[
        (1151700,"DAYZ LIVONIA",crate::gui::art::get("dlc_entry_1151700.jpg"),"Explore Livonia, a forested region with rivers, villages and an underground bunker."),
        (2968040,"DAYZ FROSTLINE",crate::gui::art::get("dlc_entry_2968040.jpg"),"Survive the cold on Sakhal, a volcanic archipelago with limited food and water."),
        (3816030,"DAYZ BADLANDS",crate::gui::art::get("dlc_entry_3816030.jpg"),"Explore the arid Nasdara region. Check the Steam store for availability and requirements.")
    ];
    egui::ScrollArea::vertical().show(ui, |ui| {
        for (id, title, img, desc) in entries {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 228.), Sense::hover());
            let y = r.top() + 10.;
            icon(ui, title, img, rect(246., y, 350., 198.), WHITE);
            if app.views.owned.contains(&id) {
                icon(
                    ui,
                    "owned",
                    crate::gui::art::get("owned_banner.png"),
                    rect(496., y + 20., 100., 25.),
                    WHITE,
                );
                text(ui, 547., y + 32., "Owned", 14., WHITE);
            }
            ui.painter().display_text(
                pos2(616., y + 12.),
                Align2::LEFT_CENTER,
                title,
                FontId::new(20., egui::FontFamily::Name("bold".into())),
                WHITE,
            );
            let max_width = (r.right() - 636.).max(100.);
            if !super::typography::paragraph(
                ui.painter(),
                pos2(616., y + 47.),
                desc,
                max_width,
                17.,
                WHITE,
            ) {
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = max_width;
                job.append(
                    desc,
                    0.,
                    egui::text::TextFormat {
                        font_id: FontId::proportional(14.),
                        color: WHITE,
                        line_height: Some(17.),
                        ..Default::default()
                    },
                );
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(pos2(616., y + 35.), galley, WHITE);
            }
            if button(ui, rect(616., y + 170., 150., 28.), "OPEN STORE", true) {
                steam_link(
                    ui,
                    app,
                    &format!("https://store.steampowered.com/app/{id}/"),
                );
            }
            ui.painter()
                .rect_filled(rect(r.left(), r.bottom() - 5., r.width(), 2.), 0., accent());
        }
    });
}

pub(super) fn combo(ui: &mut egui::Ui, r: Rect, key: &str, choices: &[&str], index: &mut usize) {
    let mut field =
        ui.child_ui_with_id_source(r, egui::Layout::left_to_right(egui::Align::Center), key);
    field.set_clip_rect(r.intersect(ui.clip_rect()));
    field.spacing_mut().interact_size.y = r.height();
    field.visuals_mut().widgets.inactive.weak_bg_fill = BLACK;
    field.visuals_mut().widgets.inactive.fg_stroke.color = TEXT;
    egui::ComboBox::from_id_source(key)
        .width(r.width())
        .selected_text("")
        .show_ui(&mut field, |ui| {
            for (i, c) in choices.iter().enumerate() {
                ui.selectable_value(index, i, *c);
            }
        });
    ui.painter()
        .with_clip_rect(rect(r.left() + 5., r.top(), r.width() - 32., r.height()))
        .display_text(
            pos2(r.left() + 6., r.center().y - 1.),
            Align2::LEFT_CENTER,
            choices[*index],
            FontId::proportional(14.),
            WHITE,
        );
    border(ui, r, LINE);
}
pub fn options(ui: &mut egui::Ui, app: &mut LauncherApp) {
    shade(ui, ui.max_rect(), 128);
    let before = app.views.preferences();
    let v = &mut app.views;
    let w = ui.max_rect().right();
    if v.mods_options {
        text(ui, 256., 144., "Mods Storage", 16., accent_link());
        text(
            ui,
            256.,
            193.,
            "The location and storage of Steam Workshop mods are managed by Steam client.",
            14.,
            WHITE,
        );
        text(
            ui,
            256.,
            220.,
            format!(
                "Local copies of Steam Workshop mods: {}",
                app.views.copies_dir().display()
            ),
            14.,
            WHITE,
        );
        text(ui,256.,247.,"Choose where Copy as a local mod saves new copies. Existing mods and Steam downloads stay where they are.",14.,MUTED);
        for (x, width, label) in [
            (339., 118., "Restore default"),
            (216., 100., "Change..."),
            (111., 101., "Find folder..."),
        ] {
            if button(ui, rect(w - x, 265., width, 25.), label, false) {
                match label {
                    "Find folder..." => {
                        let dir = app.views.copies_dir();
                        if let Err(e) = std::fs::create_dir_all(&dir)
                            .map_err(|e| e.to_string())
                            .and_then(|_| crate::winproc::open_folder_in_explorer(&dir))
                        {
                            app.fail(e);
                        }
                    }
                    "Change..." => {
                        if let Some(p) = app.views.pick_folder("Local mod copies") {
                            app.views.copies = Some(p)
                        }
                    }
                    _ => app.views.copies = None,
                }
            }
        }
        text(ui, 256., 326., "Watched Folders", 16., accent_link());
        text(
            ui,
            256.,
            374.,
            "Select folders that contain DayZ mods.",
            14.,
            WHITE,
        );
        let note="Launcher will automatically detect mods in these folders and include them on the “MODS” page. Newly added mods will be marked by an auto-included label.";
        if !super::typography::paragraph(ui.painter(), pos2(256., 406.), note, w - 279., 17., MUTED)
        {
            let galley =
                ui.painter()
                    .layout(note.into(), FontId::proportional(14.), MUTED, w - 279.);
            ui.painter().galley(pos2(256., 393.), galley, MUTED);
        }
        if button(
            ui,
            rect(w - 292., 437., 147., 25.),
            "Add custom folder...",
            false,
        ) {
            app.local_open = true;
        }
        if button(
            ui,
            rect(w - 140., 437., 130., 25.),
            "Add 'DayZ' folder",
            false,
        ) {
            let path = app.paths.game_dir.display().to_string();
            if !app.views.watched.contains(&path) {
                app.views.watched.push(path);
                mods_page::refresh(app);
            }
        }
        let mut remove = None;
        for (i, path) in app.views.watched.iter().enumerate() {
            let cy = 488. + 28. * i as f32;
            text(ui, 256., cy, path, 14., TEXT);
            if button(ui, rect(w - 100., cy - 12., 90., 24.), "Remove", false) {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            app.views.watched.remove(i);
            mods_page::refresh(app);
        }
        mods_page::local_dialog(ui, app);
    } else {
        if v.protocol_status.is_none() {
            v.protocol_status = Some(crate::protocol::status());
        }
        let area = egui::ScrollArea::vertical()
            .id_source("launcher-options")
            .auto_shrink([false, false]);
        #[cfg(debug_assertions)]
        let area = super::screenshots::scroll(area, app.captures.as_ref());
        let mut open_cfg = false;
        let mut do_upd_check = false;
        let mut do_upd_download: Option<(String, String, crate::updates::ReleaseAssets)> = None;
        let mut do_upd_apply = false;
        let mut open_data_err: Option<String> = None;
        area.show(ui, |ui| {
                let (canvas, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 1210.), Sense::hover());
                let oy = canvas.top() - 120.;
                text(ui, 256., 144. + oy, "Configuration", 16., accent_link());
                for (y, s) in [
                    (198., "Language:"),
                    (278., "Action after game start:"),
                    (316., "Default page:"),
                ] {
                    text(ui, 256., y + oy, s, 14., WHITE);
                }
                combo(
                    ui,
                    rect(413., 185. + oy, 300., 28.),
                    "language",
                    &["English (United States) (English)"],
                    &mut 0,
                );
                combo(
                    ui,
                    rect(413., 265. + oy, 300., 28.),
                    "after",
                    &["Do nothing", "Minimize Launcher", "Close Launcher"],
                    &mut v.after_start,
                );
                combo(
                    ui,
                    rect(413., 303. + oy, 200., 28.),
                    "default",
                    &["News", "Parameters", "Mods", "BattlEye", "DLC", "Servers"],
                    &mut v.default_page,
                );
                text(ui, 256., 412. + oy, "Compatibility", 16., accent_link());
                text(ui, 256., 548. + oy, "One-click join", 16., accent_link());
                check(
                    ui,
                    258.,
                    580. + oy,
                    "Automatically subscribe to missing Steam Workshop mods when joining a server",
                    &mut v.auto_subscribe,
                    "auto-subscribe",
                );
                text(
                    ui,
                    258.,
                    604. + oy,
                    "Applies to all servers. Recovered lists still require review.",
                    14.,
                    MUTED,
                );
                check(
                    ui,
                    258.,
                    632. + oy,
                    "Fast server handshake (skip splash/intro, pre-warm mod cache, auto CPU cores)",
                    &mut v.fast_join,
                    "fast-join",
                );
                text(
                    ui,
                    258.,
                    656. + oy,
                    "Pre-warms mod configs & scripts into RAM and skips splash/menu overhead. Never modifies game files.",
                    14.,
                    MUTED,
                );
                text(ui, 256., 692. + oy, "Performance & Network", 16., accent_link());
                text(ui, 256., 724. + oy, "Server refresh speed:", 14., WHITE);
                let mut speed_idx = v.refresh_speed.index();
                combo(
                    ui,
                    rect(413., 710. + oy, 200., 28.),
                    "refresh-speed",
                    &[
                        "Safe (router-friendly)",
                        "Fast (adaptive)",
                        "Ludicrous (max UDP)",
                    ],
                    &mut speed_idx,
                );
                v.refresh_speed = NetworkSpeed::from_index(speed_idx);
                check(
                    ui,
                    636.,
                    724. + oy,
                    "Show performance HUD (Ctrl+Shift+P)",
                    &mut v.perf_hud,
                    "perf-hud",
                );
                text(ui, 256., 764. + oy, "Desktop Integration", 16., accent_link());
                let reg_current = matches!(
                    v.protocol_status,
                    Some(crate::protocol::RegistrationStatus::RegisteredCurrent)
                );
                let btn_label = if reg_current {
                    "Unregister dayz:// links"
                } else {
                    "Register dayz:// join links"
                };
                if button(ui, rect(258., 784. + oy, 224., 28.), btn_label, !reg_current) {
                    let res = if reg_current {
                        crate::protocol::unregister()
                    } else {
                        crate::protocol::register()
                    };
                    match res {
                        Ok(()) => {
                            v.protocol_error = None;
                            v.protocol_status = Some(crate::protocol::status());
                        }
                        Err(e) => {
                            v.protocol_error = Some(e.to_string());
                        }
                    }
                }
                let (status_msg, status_col) = if let Some(err) = &v.protocol_error {
                    (err.as_str(), RED_HOVER)
                } else {
                    match &v.protocol_status {
                        Some(crate::protocol::RegistrationStatus::RegisteredCurrent) => (
                            "Registered for current user (no admin required)",
                            Color32::from_rgb(0x00, 0xE0, 0x90),
                        ),
                        Some(crate::protocol::RegistrationStatus::RegisteredOther(_)) => (
                            "Registered to another executable",
                            Color32::from_rgb(0xE0, 0xA8, 0x2E),
                        ),
                        _ => ("Not registered · opt-in only", MUTED),
                    }
                };
                text(ui, 496., 798. + oy, status_msg, 13.5, status_col);
                text(
                    ui,
                    258.,
                    826. + oy,
                    "Opens dayz://connect/IP:PORT links directly in the launcher's Join Review.",
                    13.5,
                    MUTED,
                );
                text(ui, 256., 864. + oy, "Updates & Support", 16., accent_link());
                check(
                    ui,
                    258.,
                    892. + oy,
                    "Automatically download and install launcher updates",
                    &mut v.auto_update,
                    "auto-update",
                );
                let check_label = if app.update_checking {
                    "Checking…"
                } else {
                    "Check for updates"
                };
                if button(ui, rect(258., 914. + oy, 168., 28.), check_label, false)
                    && !app.update_checking
                    && app.update_download.is_none()
                    && app.update_verifying.is_none()
                {
                    do_upd_check = true;
                }
                let cy_upd = 928. + oy;
                if let Some(staged) = app.update_staged.clone() {
                    let msg = if let Some(deadline) = app.update_auto_apply_at {
                        let secs = deadline
                            .saturating_duration_since(std::time::Instant::now())
                            .as_secs()
                            .saturating_add(1);
                        format!("Installing v{} in {secs}s…", staged.version)
                    } else if app.update_install_on_close {
                        format!("Update v{} ready (installs on close)", staged.version)
                    } else {
                        format!("Update v{} ready", staged.version)
                    };
                    text(
                        ui,
                        440.,
                        cy_upd,
                        msg,
                        13.5,
                        Color32::from_rgb(0x00, 0xE0, 0x90),
                    );
                    if button(ui, rect(690., 914. + oy, 138., 28.), "Update & Restart", true) {
                        do_upd_apply = true;
                    }
                    if app.update_auto_apply_at.is_some()
                        && button(ui, rect(838., 914. + oy, 86., 28.), "On Close", false)
                    {
                        app.update_auto_apply_at = None;
                        app.update_install_on_close = true;
                    }
                } else if let Some(ver) = app.update_verifying.clone() {
                    text(
                        ui,
                        440.,
                        cy_upd,
                        format!("Verifying v{ver} SHA-256…"),
                        13.5,
                        Color32::from_rgb(0xE0, 0xA8, 0x2E),
                    );
                } else if let Some((ver, dl, total)) = app.update_download.clone() {
                    let pct = if total > 0 {
                        ((dl as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as u64
                    } else {
                        0
                    };
                    let msg = if total > 0 {
                        format!("Downloading v{ver} ({pct}%)…")
                    } else {
                        format!("Downloading v{ver}…")
                    };
                    text(ui, 440., cy_upd, msg, 13.5, MUTED);
                } else if app.update_checking {
                    text(ui, 440., cy_upd, "Checking GitHub releases…", 13.5, MUTED);
                } else if let Some((err, url)) = app.update_error.clone() {
                    let short: String = err.chars().take(48).collect();
                    text(ui, 440., cy_upd, short, 13.0, Color32::from_rgb(0xE0, 0xA8, 0x2E));
                    if crate::updates::is_valid_release_url(&url)
                        && button(ui, rect(760., 914. + oy, 104., 28.), "GitHub ↗", false)
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                } else {
                    match app.update_status.clone() {
                        None => text(
                            ui,
                            440.,
                            cy_upd,
                            format!(
                                "Version {} · {}",
                                env!("CARGO_PKG_VERSION"),
                                if v.auto_update {
                                    "automatic updates enabled"
                                } else {
                                    "manual check"
                                }
                            ),
                            13.5,
                            MUTED,
                        ),
                        Some(crate::updates::UpdateCheck::UpToDate { latest, .. }) => text(
                            ui,
                            440.,
                            cy_upd,
                            format!("Up to date (v{latest})"),
                            13.5,
                            Color32::from_rgb(0x00, 0xE0, 0x90),
                        ),
                        Some(crate::updates::UpdateCheck::Available {
                            latest,
                            url,
                            assets,
                            ..
                        }) => {
                            text(
                                ui,
                                440.,
                                cy_upd,
                                format!("Update available: v{latest}"),
                                13.5,
                                Color32::from_rgb(0xE0, 0xA8, 0x2E),
                            );
                            if button(
                                ui,
                                rect(626., 914. + oy, 142., 28.),
                                "Download & Install",
                                true,
                            ) {
                                do_upd_download = Some((latest, url.clone(), assets));
                            }
                            if button(ui, rect(778., 914. + oy, 96., 28.), "GitHub ↗", false) {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                            }
                        }
                        Some(crate::updates::UpdateCheck::Error(err)) => {
                            text(ui, 440., cy_upd, err, 13.5, MUTED);
                        }
                    }
                }
                if button(ui, rect(258., 956. + oy, 168., 28.), "Open data folder", false) {
                    if let Some(dir) = session::path("") {
                        if let Err(e) = std::fs::create_dir_all(&dir)
                            .map_err(|e| e.to_string())
                            .and_then(|_| crate::winproc::open_folder_in_explorer(&dir))
                        {
                            open_data_err = Some(e);
                        }
                    }
                }
                if button(ui, rect(436., 956. + oy, 168., 28.), "Copy diagnostics", false) {
                    let backend = if cfg!(feature = "wgpu-backend") {
                        "wgpu"
                    } else {
                        "glow"
                    };
                    let enabled = app.mod_list.iter().filter(|m| m.enabled).count();
                    let summary = format!(
                        "DayZ Rust Launcher v{} | DayZ {} | Windows x86_64 | Backend: {} | Mods: {} ({} enabled) | Safe mode: {}",
                        env!("CARGO_PKG_VERSION"),
                        app.game_version,
                        backend,
                        app.mod_list.len(),
                        enabled,
                        app.safe_mode
                    );
                    ui.output_mut(|o| o.copied_text = summary);
                    app.support_notice = Some("Copied redacted summary to clipboard".into());
                }
                if let Some(msg) = &app.support_notice {
                    text(
                        ui,
                        618.,
                        970. + oy,
                        msg,
                        13.5,
                        Color32::from_rgb(0x00, 0xE0, 0x90),
                    );
                }
                text(
                    ui,
                    258.,
                    996. + oy,
                    "Updates are verified with SHA-256 before installing. Diagnostics exclude Steam IDs and local paths.",
                    13.5,
                    MUTED,
                );
                text(ui, 256., 1036. + oy, "Appearance & Layout", 16., accent_link());
                text(ui, 256., 1070. + oy, "Accent theme:", 14., WHITE);
                let mut accent_idx = v.accent_theme.index();
                combo(
                    ui,
                    rect(413., 1056. + oy, 220., 28.),
                    "accent-theme",
                    &[
                        "DayZ Red (Classic)",
                        "Tactical Olive",
                        "Frostline Cyan",
                        "Amber Night",
                    ],
                    &mut accent_idx,
                );
                let next_theme = AccentTheme::from_index(accent_idx);
                if next_theme != v.accent_theme {
                    v.accent_theme = next_theme;
                    super::set_accent(ui.ctx(), next_theme);
                }
                check(
                    ui,
                    258.,
                    1102. + oy,
                    "Compact Pro server table (30px rows, shows ~40% more servers)",
                    &mut v.compact_servers,
                    "compact-servers",
                );
                text(ui, 256., 1138. + oy, "DayZ Game Config", 16., accent_link());
                let open_cfg_clicked = button(
                    ui,
                    rect(258., 1160. + oy, 250., 28.),
                    "Open DayZ Config & FPS Tweaker…",
                    false,
                );
                text(
                    ui,
                    522.,
                    1174. + oy,
                    "Backup keybinds/HUD & tune FPS safely",
                    13.5,
                    MUTED,
                );
                if open_cfg_clicked {
                    open_cfg = true;
                }
                for (idx, (y, label)) in [
                    (239., "Minimize Launcher to tray"),
                    (357., "Use Steam client instead of the web browser"),
                    (469., "Disable Launcher's UI hardware acceleration"),
                    (511., "Use an old system dialog for the folder selection"),
                ]
                .into_iter()
                .enumerate()
                {
                    let selected = match idx {
                        0 => &mut v.tray,
                        1 => &mut v.steam_links,
                        2 => &mut v.software,
                        _ => &mut v.classic,
                    };
                    check(ui, 258., y + oy, label, selected, idx);
                    if idx == 2 && *selected {
                        text(ui, 620., y + oy, "Applies on restart", 14., MUTED);
                    }
                }
            });
        if open_cfg {
            app.open_config_modal();
        }
        if do_upd_check {
            app.start_update_check(true);
        }
        if let Some((latest, url, assets)) = do_upd_download {
            app.start_update_download(latest, url, assets, true);
        }
        if do_upd_apply {
            app.apply_staged_update_now(ui.ctx(), true);
        }
        if let Some(e) = open_data_err {
            app.fail(e);
        }
    }
    if app.views.preferences() != before && !app.safe_mode && !app.offline() {
        app.views.save();
    }
}

#[derive(Default)]
pub struct Parameters {
    pub all: bool,
    query: String,
    favorites: Vec<String>,
    enabled: [bool; 20],
    values: [String; 20],
}
const FIELDS: [(&str, &str, bool); 20] = [
    ("mod", "Mods", true),
    ("window", "Force window mode", false),
    ("name", "Profile name", true),
    ("", "Command line", true),
    ("par", "Parameter file", true),
    ("filePatching", "Enable file patching", false),
    ("doLogs", "Logging", false),
    ("world", "World", true),
    ("profiles", "Profile folder", true),
    ("mission", "Mission", true),
    ("connect", "Server address", true),
    ("port", "Server port", true),
    ("password", "Server Password", true),
    ("buldozer", "Buldozer", false),
    ("noPause", "No Pause", true),
    ("cpuCount", "CPU cores", true),
    ("noSplash", "Skip splash screens", false),
    ("skipIntro", "Skip intro video", false),
    ("noborder", "Borderless window", false),
    ("malloc", "Memory allocator", true),
];
impl Parameters {
    pub(super) fn snapshot(&self) -> Vec<(usize, String)> {
        self.values
            .iter()
            .enumerate()
            .filter(|(i, _)| self.enabled[*i] && !matches!(*i, 3 | 12))
            .map(|(i, v)| (i, v.clone()))
            .collect()
    }
    pub(super) fn restore(&mut self, items: &[(usize, String)]) {
        for (i, value) in items {
            if *i < FIELDS.len() && !matches!(*i, 3 | 12) {
                self.enabled[*i] = true;
                self.values[*i] = value.clone();
            }
        }
    }
    pub(super) fn clear_all(&mut self) {
        self.enabled.fill(false);
        self.values.fill(String::new());
    }
    pub(super) fn apply_entries(&mut self, entries: &[(usize, String)], clear_tweaks_only: bool) {
        for idx in [15, 16, 17, 18, 19] {
            self.enabled[idx] = false;
            self.values[idx].clear();
        }
        if !clear_tweaks_only {
            self.restore(entries);
        }
    }
    pub fn command_enabled(&self) -> bool {
        self.enabled[3]
    }
    pub fn set_command(&mut self, on: bool) {
        self.enabled[3] = on;
    }
    pub fn arguments(&self) -> Vec<String> {
        FIELDS
            .iter()
            .enumerate()
            .filter_map(|(i, (key, _, input))| {
                if !self.enabled[i] || key.is_empty() {
                    return None;
                }
                let value = self.values[i].trim();
                if !input || (*key == "noPause" && value.is_empty()) {
                    Some(format!("-{key}"))
                } else if value.is_empty() {
                    None
                } else {
                    Some(format!("-{key}={value}"))
                }
            })
            .collect()
    }
}
pub fn parameters(ui: &mut egui::Ui, app: &mut LauncherApp) {
    let writable = !app.safe_mode && !app.offline();
    let bar = toolbar(ui);
    let p = &mut app.views.params;
    let stroke = Stroke::new(2.0_f32, WHITE);
    let arc: Vec<_> = (0..18)
        .map(|i| {
            let a = -2.7 + i as f32 * 0.26;
            pos2(256. + a.cos() * 6., 140. + a.sin() * 6.)
        })
        .collect();
    ui.painter().add(egui::Shape::line(arc, stroke));
    ui.painter().add(egui::Shape::convex_polygon(
        vec![pos2(248., 133.), pos2(255., 140.), pos2(248., 140.)],
        WHITE,
        Stroke::NONE,
    ));
    text(ui, 274., 140., "Restore defaults", 14., WHITE);
    if hit(ui, rect(236., 120., 170., 40.), "restore").clicked() {
        p.clear_all();
        app.params_text.clear();
        p.query.clear();
        app.profiles.active = None;
        if writable {
            app.profiles.save();
        }
    }
    let show_profiles = if p.all {
        bar.width() >= 880.
    } else {
        bar.width() >= 640.
    };
    let mut apply_profile_name: Option<Option<String>> = None;
    let mut save_active = false;
    let mut delete_active = false;
    let mut apply_tweak: Option<crate::profiles::QuickTweak> = None;
    let mut open_cfg = false;
    if show_profiles {
        let mut names: Vec<String> = vec!["(Default)".into()];
        for prof in &app.profiles.profiles {
            names.push(prof.name.clone());
        }
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let prev_idx = app
            .profiles
            .active
            .as_deref()
            .and_then(|a| {
                app.profiles
                    .profiles
                    .iter()
                    .position(|pr| pr.name.eq_ignore_ascii_case(a))
            })
            .map(|i| i + 1)
            .unwrap_or(0);
        let mut chosen_idx = prev_idx;
        combo(
            ui,
            rect(418., 126., 162., 28.),
            "launch-profile-combo",
            &name_refs,
            &mut chosen_idx,
        );
        if chosen_idx != prev_idx {
            apply_profile_name = Some(if chosen_idx == 0 {
                None
            } else {
                Some(names[chosen_idx].clone())
            });
        }
        if button(ui, rect(586., 126., 52., 28.), "Save", false) {
            save_active = true;
        }
        if button(ui, rect(644., 126., 50., 28.), "New", false) {
            app.profile_new_open = true;
            app.profile_new_name.clear();
        }
        if app.profiles.active.is_some()
            && button(ui, rect(700., 126., 44., 28.), "Del", false)
        {
            delete_active = true;
        }
        let tweak_btn = rect(752., 126., 96., 28.);
        let tweak_clicked = button(ui, tweak_btn, "Tweaks    ", false);
        chevron(
            ui,
            pos2(tweak_btn.right() - 15., tweak_btn.center().y),
            app.tweaks_menu,
            TEXT,
        );
        if tweak_clicked {
            app.tweaks_menu = !app.tweaks_menu;
        }
        if app.tweaks_menu {
            let cpu = crate::profiles::recommended_cpu_count();
            let fps_label = format!("High FPS (Auto {cpu} cores)");
            let area = rect(752., 156., 210., 144.);
            if let Some(idx) = menu(
                ui,
                "tweaks-popup",
                area,
                &[
                    &fps_label,
                    "Fast Borderless",
                    "Creator / Modding",
                    "Clear Performance Tweaks",
                ],
            ) {
                apply_tweak = Some(match idx {
                    0 => crate::profiles::QuickTweak::HighFps,
                    1 => crate::profiles::QuickTweak::FastBorderless,
                    2 => crate::profiles::QuickTweak::CreatorDebug,
                    _ => crate::profiles::QuickTweak::ClearTweaks,
                });
                app.tweaks_menu = false;
            }
            if dismissed(ui, area.union(tweak_btn)) {
                app.tweaks_menu = false;
            }
        }
        if (!p.all || bar.right() - 253. >= 992.)
            && button(ui, rect(856., 126., 128., 28.), "Game Config…", false)
        {
            open_cfg = true;
        }
    }
    if p.all {
        search(
            ui,
            rect(bar.right() - 253., 124., 250., 32.),
            &mut p.query,
            "Search parameters (Ctrl+F)",
        );
    }
    let area = egui::ScrollArea::vertical().id_source(("parameters", p.all));
    #[cfg(debug_assertions)]
    let area = super::screenshots::scroll(area, app.captures.as_ref());
    let mut changed = false;
    area.show(ui, |ui| {
        let q = if p.all {
            p.query.to_lowercase()
        } else {
            String::new()
        };
        for (i, (key, label, field)) in FIELDS.into_iter().enumerate() {
            let fav = p.favorites.iter().any(|s| s == key);
            if !p.all && !fav {
                continue;
            }
            if p.all && q.is_empty() {
                if let Some(title) = match i {
                    0 => Some("Basic"),
                    4 => Some("Advanced"),
                    10 => Some("Client"),
                    13 => Some("Author"),
                    15 => Some("Performance"),
                    _ => None,
                } {
                    let (r, _) = ui.allocate_exact_size(
                        vec2(
                            ui.available_width(),
                            match i {
                                0 => 51.,
                                4 => 52.,
                                _ => 50.,
                            },
                        ),
                        Sense::hover(),
                    );
                    shade(ui, r, 85);
                    text(ui, 256., r.center().y - 2., title, 16., accent_link());
                }
            }
            if p.all && !label.to_lowercase().contains(&q) && !key.to_lowercase().contains(&q) {
                continue;
            }
            let (r, res) = ui.allocate_exact_size(
                vec2(ui.available_width(), if i == 3 { 86. } else { 40. }),
                Sense::hover(),
            );
            let y = r.center().y;
            shade(
                ui,
                rect(r.left(), r.top(), r.width(), r.height() - 1.),
                if res.hovered() { 210 } else { 85 },
            );
            if res.hovered() || ui.rect_contains_pointer(r) {
                let star = rect(238., y - 15., 35., 30.);
                icon(
                    ui,
                    if fav { "param-fav" } else { "param-unfav" },
                    crate::gui::art::get(if fav {
                        "favorite.png"
                    } else {
                        "not_favorite.png"
                    }),
                    rect(246., y - 8., 16., 16.),
                    if fav {
                        WHITE
                    } else {
                        Color32::from_gray(120)
                    },
                );
                if hit(ui, star, ("favorite", i)).clicked() {
                    changed = true;
                    if fav {
                        p.favorites.retain(|s| s != key);
                    } else {
                        p.favorites.push(key.into());
                    }
                }
            }
            ui.painter().display_text(
                pos2(512., y - if p.all && i != 3 { 1. } else { 0. }),
                Align2::RIGHT_CENTER,
                format!("{label}:"),
                FontId::proportional(14.),
                WHITE,
            );
            let check_rect = rect(525., y - 10., 20., 20.);
            shade(ui, check_rect, 140);
            border(ui, check_rect, TEXT);
            if hit(ui, check_rect, ("enabled", i)).clicked() {
                p.enabled[i] = !p.enabled[i];
            }
            if p.enabled[i] {
                draw_checkmark(ui.painter(), check_rect.center(), 10., WHITE);
            }
            if !field {
                continue;
            }
            let field_rect = rect(558., if i == 3 { r.top() + 1. } else { y - 13. }, 300., 26.);
            let value = if i == 3 {
                &mut app.params_text
            } else {
                &mut p.values[i]
            };
            let mut child = ui.child_ui_with_id_source(
                field_rect,
                egui::Layout::left_to_right(egui::Align::Center),
                ("value", i),
            );
            shade(ui, field_rect, if p.enabled[i] { 225 } else { 95 });
            if child
                .add(
                    egui::TextEdit::singleline(value)
                        .password(i == 12)
                        .desired_width(if matches!(i, 0 | 4 | 7 | 8 | 9 | 11 | 14 | 15 | 19) {
                            250.
                        } else {
                            290.
                        })
                        .frame(false)
                        .text_color(TEXT),
                )
                .changed()
            {
                p.enabled[i] = true;
            }
            if matches!(i, 0 | 4 | 8 | 9) {
                shade(ui, rect(837., y - 13., 21., 26.), 113);
                border(ui, rect(837., y - 13., 21., 26.), LINE);
                text(ui, 841., y, "...", 14., MUTED);
                if hit(ui, rect(837., y - 13., 21., 26.), ("pick", i)).clicked() {
                    let dialog = rfd::FileDialog::new().set_title(label);
                    let picked = if i == 4 {
                        dialog
                            .add_filter("Parameter file", &["par", "txt"])
                            .pick_file()
                    } else {
                        desktop::folder(label, app.views.classic)
                    };
                    if let Some(path) = picked {
                        if i == 0 && !value.is_empty() {
                            value.push(';');
                            value.push_str(&path.to_string_lossy());
                        } else {
                            *value = path.display().to_string()
                        }
                        p.enabled[i] = true;
                    }
                }
            }
            if i == 7 && ui.rect_contains_pointer(r) {
                if let Some(cursor) = ui.ctx().pointer_hover_pos() {
                    egui::show_tooltip_at(ui.ctx(), res.id, Some(cursor + vec2(0., 58.)), |ui| {
                        ui.set_min_width(282.);
                        ui.label("Command line parameter: -world=");
                        ui.add_space(7.);
                        ui.label("Selects a game world to be loaded by default.");
                    });
                }
            }
            if i == 14 && value.is_empty() {
                text(ui, 562., y, "-1", 14., MUTED);
            }
            if i == 11 {
                for (offset, delta) in [(558., -1), (837., 1)] {
                    if hit(ui, rect(offset, y - 13., 21., 26.), ("port", delta)).clicked() {
                        let n = value.parse::<u16>().unwrap_or(0);
                        *value = n.saturating_add_signed(delta).to_string();
                        p.enabled[i] = true;
                    }
                }
            }
            if i == 11 {
                for (x, sign) in [(569., -1.), (847., 1.)] {
                    let c = pos2(x, y);
                    ui.painter().add(egui::Shape::line(
                        vec![
                            c + vec2(-sign * 3., -5.),
                            c + vec2(sign * 2., 0.),
                            c + vec2(-sign * 3., 5.),
                        ],
                        Stroke::new(1_f32, MUTED),
                    ));
                }
                if value.is_empty() {
                    text(ui, 703., y, "0", 14., MUTED);
                }
            }
            if matches!(i, 7 | 14 | 15 | 19) {
                chevron(ui, pos2(846., y), false, MUTED);
                let popup = ui.id().with(("parameter-choice", i));
                let response = hit(ui, rect(835., y - 13., 23., 26.), ("dropdown", i));
                if response.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(popup));
                }
                egui::popup_below_widget(ui, popup, &response, |ui| {
                    let choices: &[&str] = match i {
                        7 => &["empty", "chernarusplus", "enoch", "sakhal", "nasdara"],
                        14 => &["-1", "0", "1"],
                        15 => &["2", "4", "6", "8", "12", "16"],
                        _ => &["system", "tbb4malloc_bi_x64"],
                    };
                    for &choice in choices {
                        if ui.selectable_label(value == choice, choice).clicked() {
                            *value = choice.into();
                            p.enabled[i] = true;
                        }
                    }
                });
            }
            if i == 3 {
                for (line, s) in [
                    "These parameters were passed to Launcher",
                    "using the command line and will be passed",
                    "through to the game.",
                ]
                .iter()
                .enumerate()
                {
                    text(
                        ui,
                        562.,
                        r.top() + 39. + 17. * line as f32,
                        s,
                        14.,
                        Color32::from_gray(90),
                    );
                }
            }
        }
    });
    if changed && !app.safe_mode && !app.offline() {
        app.views.save();
    }
    if let Some(tweak) = apply_tweak {
        let cpu = crate::profiles::recommended_cpu_count();
        let entries = crate::profiles::quick_tweak_entries(tweak, cpu);
        let clear_only = tweak == crate::profiles::QuickTweak::ClearTweaks;
        app.views.params.apply_entries(&entries, clear_only);
        app.push_log(match tweak {
            crate::profiles::QuickTweak::HighFps => {
                format!("Applied High FPS tweak ({cpu} CPU cores).")
            }
            crate::profiles::QuickTweak::FastBorderless => {
                "Applied Fast Borderless launch tweak.".into()
            }
            crate::profiles::QuickTweak::CreatorDebug => {
                "Applied Creator / Modding launch tweak.".into()
            }
            crate::profiles::QuickTweak::ClearTweaks => {
                "Cleared performance tweak flags.".into()
            }
        });
    }
    if let Some(sel) = apply_profile_name {
        match sel {
            None => {
                app.profiles.active = None;
                if !app.safe_mode && !app.offline() {
                    app.profiles.save();
                }
            }
            Some(name) => {
                if let Some(prof) = app.profiles.get(&name).cloned() {
                    app.views.params.clear_all();
                    app.views.params.restore(&prof.parameters);
                    app.params_text = prof.raw_args;
                    app.views.params.set_command(prof.command_enabled);
                    app.use_be = prof.use_be;
                    app.profiles.active = Some(prof.name.clone());
                    if let Some(preset_name) = prof.preset_name {
                        if app.presets.iter().any(|pr| pr.name == preset_name) {
                            app.active_preset = Some(preset_name);
                            mods_page::apply_preset(app);
                            app.recompute_mod_graph();
                        }
                    }
                    if !app.safe_mode && !app.offline() {
                        app.profiles.save();
                    }
                    app.push_log(format!("Loaded launch profile \"{}\".", prof.name));
                }
            }
        }
    }
    if save_active {
        if let Some(active) = app.profiles.active.clone() {
            let prof = crate::profiles::LaunchProfile {
                name: active.clone(),
                parameters: app.views.params.snapshot(),
                raw_args: app.params_text.clone(),
                command_enabled: app.views.params.command_enabled(),
                use_be: app.use_be,
                preset_name: app.active_preset.clone(),
            };
            if let Err(e) = app.profiles.upsert(prof) {
                app.fail(e);
            } else if !app.safe_mode && !app.offline() {
                app.profiles.save();
                app.push_log(format!("Saved launch profile \"{active}\"."));
            }
        } else {
            app.profile_new_open = true;
            app.profile_new_name.clear();
        }
    }
    if delete_active {
        if let Some(active) = app.profiles.active.clone() {
            if app.profiles.delete(&active) {
                if !app.safe_mode && !app.offline() {
                    app.profiles.save();
                }
                app.push_log(format!("Deleted launch profile \"{active}\"."));
            }
        }
    }
    if app.profile_new_open {
        let mut open = app.profile_new_open;
        let mut saved = false;
        egui::Window::new("New launch profile")
            .open(&mut open)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.label("Profile name (saves launch parameters, BattlEye toggle, and optional preset):");
                ui.add(
                    egui::TextEdit::singleline(&mut app.profile_new_name)
                        .hint_text("e.g. PvP High FPS")
                        .desired_width(260.),
                );
                ui.checkbox(&mut app.profile_link_preset, "Link current mod preset");
                ui.horizontal(|ui| {
                    if ui.button("Save profile").clicked() {
                        let prof = crate::profiles::LaunchProfile {
                            name: app.profile_new_name.clone(),
                            parameters: app.views.params.snapshot(),
                            raw_args: app.params_text.clone(),
                            command_enabled: app.views.params.command_enabled(),
                            use_be: app.use_be,
                            preset_name: if app.profile_link_preset {
                                app.active_preset.clone()
                            } else {
                                None
                            },
                        };
                        match app.profiles.upsert(prof) {
                            Ok(()) => {
                                if !app.safe_mode && !app.offline() {
                                    app.profiles.save();
                                }
                                app.push_log(format!(
                                    "Created launch profile \"{}\".",
                                    app.profiles.active.as_deref().unwrap_or_default()
                                ));
                                app.profile_new_name.clear();
                                saved = true;
                            }
                            Err(e) => app.fail(e),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        saved = true;
                    }
                });
            });
        app.profile_new_open = open && !saved;
    }
    if open_cfg {
        app.open_config_modal();
    }
}
pub(super) fn steam_link(ui: &egui::Ui, app: &LauncherApp, url: &str) {
    let url = if app.views.steam_links {
        format!("steam://openurl/{url}")
    } else {
        url.to_owned()
    };
    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passwords_and_raw_arguments_never_enter_preferences() {
        let mut p = Parameters::default();
        p.enabled.fill(true);
        p.values[12] = "secret".into();
        assert!(!p.snapshot().iter().any(|(i, _)| matches!(i, 3 | 12)));
    }
    #[test]
    fn disabled_empty_and_raw_fields_are_excluded() {
        let mut p = Parameters::default();
        p.enabled[1] = true;
        p.enabled[2] = true;
        p.enabled[3] = true;
        p.values[8] = "Unused".into();
        p.enabled[14] = true;
        assert_eq!(p.arguments(), ["-window", "-noPause"]);
        p.values[2] = "Player".into();
        assert_eq!(p.arguments(), ["-window", "-name=Player", "-noPause"]);
    }
    #[test]
    fn performance_fields_append_without_shifting_existing_indices() {
        assert_eq!(FIELDS[12].0, "password");
        assert_eq!(FIELDS[14].0, "noPause");
        assert_eq!(FIELDS[15].0, "cpuCount");
        assert_eq!(FIELDS[16].0, "noSplash");
        assert_eq!(FIELDS[17].0, "skipIntro");
        assert_eq!(FIELDS[18].0, "noborder");
        assert_eq!(FIELDS[19].0, "malloc");
        let mut p = Parameters::default();
        p.apply_entries(
            &[
                (15, "8".into()),
                (16, String::new()),
                (17, String::new()),
                (18, String::new()),
                (19, "system".into()),
            ],
            false,
        );
        assert_eq!(
            p.arguments(),
            ["-cpuCount=8", "-noSplash", "-skipIntro", "-noborder", "-malloc=system"]
        );
    }
    #[test]
    fn accent_theme_default_matches_vanilla_red() {
        assert_eq!(AccentTheme::default(), AccentTheme::DayzRed);
        assert_eq!(AccentTheme::DayzRed.primary(), RED);
        assert_eq!(AccentTheme::DayzRed.hover(), RED_HOVER);
        for i in 0..4 {
            assert_eq!(AccentTheme::from_index(i).index(), i);
        }
    }
    #[test]
    fn legacy_preferences_default_fast_join_enabled() {
        let json = r#"{"default_page":2,"after_start":0,"watched":[],"favorites":[],"steam_links":true}"#;
        let prefs: Preferences = serde_json::from_str(json).unwrap();
        assert!(prefs.fast_join);
    }
    #[test]
    fn legacy_preferences_default_auto_update_enabled() {
        let json = r#"{"default_page":2,"after_start":0,"watched":[],"favorites":[],"steam_links":true}"#;
        let prefs: Preferences = serde_json::from_str(json).unwrap();
        assert!(prefs.auto_update);
    }
}
