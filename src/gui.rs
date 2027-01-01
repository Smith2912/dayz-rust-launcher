//! Launcher shell. The supplied 1248x841 reference shows Mods, with a single
//! center-cropped photo behind the rail, banner and translucent content.
mod a2s_engine;
mod art;
mod browser;
mod catalog;
mod compare;
mod desktop;
mod downloads;
mod friends;
mod intel;
mod live;
mod watcher;
pub fn initial_views(safe_mode: bool) -> pages::Views {
    if safe_mode {
        pages::Views::default()
    } else {
        pages::Views::new()
    }
}
pub use pages::NetworkSpeed;
pub mod html;
pub mod mods_page;
pub mod news_page;
mod pages;
mod review;
#[cfg(debug_assertions)]
mod screenshots;
pub mod servers_page;
pub(crate) mod session;
mod status;
mod steam;
mod telemetry;
mod typography;
mod widgets;

use self::typography::DisplayText;
use std::sync::mpsc;

use eframe::egui;

use crate::executor::{self, BattlEyeLogMode, BeEvent, GameExecutor};
use crate::locator::GamePaths;
use crate::news::{self, NewsCache, NewsPost};
use crate::params::parameters_contains_server;
use crate::presets::{self, PresetInfo};
use crate::settings::Settings;

use servers_page::ServerRow;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    News,
    Parameters,
    Mods,
    BattlEye,
    Dlc,
    Servers,
    Options,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::News => "NEWS",
            Self::Parameters => "PARAMETERS",
            Self::Mods => "MODS",
            Self::BattlEye => "BATTLEYE",
            Self::Dlc => "DLC",
            Self::Servers => "SERVERS",
            Self::Options => "OPTIONS",
        }
    }
}

struct BootstrapData {
    game_version: String,
    params_text: String,
    server_ip: String,
    server_port: String,
    mod_list: Vec<mods_page::ModEntry>,
    presets: Vec<PresetInfo>,
    active_preset: Option<String>,
    news: Option<NewsCache>,
    session: Option<session::Session>,
    intel: intel::ServerIntel,
    profiles: crate::profiles::ProfileStore,
}

#[derive(Default)]
pub(super) struct Icons {
    pub scene: Option<egui::TextureHandle>,
    pub logo: Option<egui::TextureHandle>,
    pub options: Option<egui::TextureHandle>,
    pub favorite: Option<egui::TextureHandle>,
    pub empty_star: Option<egui::TextureHandle>,
    pub lock: Option<egui::TextureHandle>,
    pub modded: Option<egui::TextureHandle>,
    pub be: Option<egui::TextureHandle>,
    pub day: Option<egui::TextureHandle>,
    pub night: Option<egui::TextureHandle>,
    pub refresh: Option<egui::TextureHandle>,
    pub sort: Option<egui::TextureHandle>,
    pub filter: Option<egui::TextureHandle>,
}

impl Icons {
    fn install(&mut self, name: &str, tex: egui::TextureHandle) {
        match name {
            "scene" => self.scene = Some(tex),
            "logo" => self.logo = Some(tex),
            "options" => self.options = Some(tex),
            "favorite" => self.favorite = Some(tex),
            "empty-star" => self.empty_star = Some(tex),
            "lock" => self.lock = Some(tex),
            "modded" => self.modded = Some(tex),
            "be" => self.be = Some(tex),
            "day" => self.day = Some(tex),
            "night" => self.night = Some(tex),
            "refresh" => self.refresh = Some(tex),
            "sort" => self.sort = Some(tex),
            "filter" => self.filter = Some(tex),
            _ => {}
        }
    }
}

type DeferredFonts = (Option<Vec<u8>>, Option<Vec<u8>>);

enum GuiEvent {
    Be(BeEvent),
    Log(String),
    Ipc(crate::instance::IpcCommand),
    Update(crate::updates::UpdateEvent),
    LanProbed(u64, Vec<ServerRow>),
    ArtReady(Vec<(&'static str, egui::ColorImage)>),
    FontsReady(Option<Vec<u8>>, Option<Vec<u8>>),
    BootstrapReady(Box<BootstrapData>),
    SignaturesReady(Vec<(String, bool)>),
    Cached(browser::ServerList, catalog::Catalog),
    ListRow(u64, ServerRow),
    Requirements(u64, Box<ServerRow>, Result<review::Requirements, String>),
    ListFinished(u64, String),
    Workshop(u64, bool, Result<(), String>),
    Error(String),
    Copied(Result<String, String>, bool),
    GameSeen(u32),
    GameGone,
    Exited(Option<i32>),
    DiagnosisReady(Box<crate::diagnostics::Diagnosis>),
    ModGraphReady(crate::mod_graph::ModGraphCache),
    DiskScanReady(Box<crate::cleaner::DiskScanReport>),
    DiskCleaned {
        deleted: usize,
        reclaimed_bytes: u64,
        errors: Vec<String>,
    },
    NewsFetched(Result<NewsCache, String>),
    DownloadEstimate(u64, telemetry::DownloadEstimate),
    PingProbeReady((String, u32), telemetry::PingProbeResult),
    LocalServerReady(u16),
    LocalServerExited {
        code: Option<i32>,
        user_stopped: bool,
    },
    ServerDetail(String, u32, String, String, u32, u32, u32), // ip, port, name, map, players, max, ping_ms
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalServerState {
    Idle,
    Starting {
        pid: u32,
        port: u16,
        query_port: u16,
        started: std::time::Instant,
    },
    Ready {
        pid: u32,
        port: u16,
        query_port: u16,
        started: std::time::Instant,
    },
}

#[derive(Clone)]
pub(super) enum CleanerAction {
    DeleteLeftover(Vec<u64>),
    Unsubscribe(Vec<u64>),
}

pub struct LauncherApp {
    #[cfg(debug_assertions)]
    captures: Option<screenshots::Run>,
    ui_context: egui::Context,
    started_at: std::time::Instant,
    frame_count: u64,
    steam_deferred: bool,
    prerefresh_done: bool,
    startup_logged: bool,
    base_warmup_started: bool,
    bootstrap_done: bool,
    art_done: bool,
    deferred_fonts: Option<DeferredFonts>,
    _instance: Option<crate::instance::InstanceGuard>,
    pub(super) update_checking: bool,
    pub(super) update_status: Option<crate::updates::UpdateCheck>,
    pub(super) update_download: Option<(String, u64, u64)>,
    pub(super) update_verifying: Option<String>,
    pub(super) update_staged: Option<crate::updates::StagedUpdate>,
    pub(super) update_error: Option<(String, String)>,
    pub(super) update_auto_apply_at: Option<std::time::Instant>,
    pub(super) update_install_on_close: bool,
    update_auto_checked: bool,
    update_launched: bool,
    pub(super) support_notice: Option<String>,
    pub(super) icons: Icons,
    cmd_args: Vec<String>,
    cmd_use_be: bool,
    session: session::Session,
    safe_mode: bool,
    capture_mode: bool,
    pending_join: Option<(ServerRow, Option<review::Requirements>)>,
    preparing: Option<crate::preflight::Job>,
    warmup: crate::warmup::WarmupController,
    mod_watch: mods_page::FolderWatch,
    steam: steam::Steam,
    desktop: desktop::Desktop,
    pub(super) downloads: downloads::DownloadTracker,
    pub(super) mod_graph_cache: crate::mod_graph::ModGraphCache,
    pub(super) mod_graph_report: crate::mod_graph::ModGraphReport,
    pub(super) mod_graph_scanning: bool,
    pub(super) mod_graph_open: bool,
    pub(super) mod_graph_notice: Option<(String, bool)>,
    pub(super) mod_graph_undo: Option<Vec<(String, bool)>>,
    pub(super) mod_graph_conflict_menu: Option<usize>,
    pub(super) mod_graph_resolve_menu: bool,
    pub(super) pack_code_input: String,
    pub(super) pack_code_notice: Option<String>,
    pub(super) cleaner_open: bool,
    pub(super) cleaner_scanning: bool,
    pub(super) cleaner_report: Option<crate::cleaner::DiskScanReport>,
    pub(super) cleaner_selected: rustc_hash::FxHashSet<u64>,
    pub(super) cleaner_confirm: Option<CleanerAction>,
    pub(super) cleaner_busy: bool,
    pub(super) cleaner_notice: Option<String>,
    pub(super) profiles: crate::profiles::ProfileStore,
    pub(super) profile_new_open: bool,
    pub(super) profile_new_name: String,
    pub(super) profile_link_preset: bool,
    pub(super) tweaks_menu: bool,
    pub(super) friends: friends::FriendsRadar,
    pub(super) intel: intel::ServerIntel,
    pub(super) watcher: watcher::SlotWatcher,
    pub(super) watch_auto_join: bool,
    pub(super) ping_probes: rustc_hash::FxHashMap<(String, u32), telemetry::PingProbeResult>,
    pub(super) ping_probing: rustc_hash::FxHashSet<(String, u32)>,
    pub(super) last_launched_server: Option<ServerRow>,
    active_session_start: Option<(intel::ServerKey, std::time::Instant)>,
    pub(super) compare_slots: [Option<compare::CompareEntry>; 2],
    pub(super) compare_open: bool,
    pub(super) updates_modal_open: bool,
    pub(super) mod_timestamps: rustc_hash::FxHashMap<u64, u32>,
    pub(super) config_modal_open: bool,
    pub(super) config_modal_tab: usize,
    pub(super) config_visual: crate::dayz_config::VisualConfig,
    pub(super) config_loaded_info: Option<crate::dayz_config::LoadedVisualConfig>,
    pub(super) config_snapshots: Vec<crate::dayz_config::SnapshotInfo>,
    pub(super) config_snapshot_name: String,
    pub(super) config_notice: Option<(String, bool)>,
    pub(super) config_restore_confirm: Option<String>,
    pub(super) local_server_open: bool,
    pub(super) local_server_cfg: crate::local_server::LocalServerConfig,
    pub(super) local_server_dir: Option<std::path::PathBuf>,
    pub(super) local_server_missions: Vec<crate::local_server::MissionOption>,
    pub(super) local_server_state: LocalServerState,
    local_server_stop_flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    local_server_thread: Option<std::thread::JoinHandle<()>>,
    pub(super) local_server_notice: Option<(String, bool)>,
    pub(super) local_server_reset_confirm: bool,
    next_launch_be_override: Option<bool>,
    pending_uri: Option<crate::protocol::ConnectUri>,
    session_be_events: Vec<(crate::executor::BattlEyeStatusCode, Option<String>)>,
    pub(super) diagnosis: Option<crate::diagnostics::Diagnosis>,
    review: review::Review,
    peers: review::discovery::Peers,
    views: pages::Views,
    status: status::SteamStatus,
    browser: servers_page::Browser,
    pub paths: GamePaths,
    game_version: String,
    pub page: Page,
    pub use_be: bool,
    pub params_text: String,
    pub server_ip: String,
    pub server_port: String,
    pub direct_open: bool,

    // servers
    pub servers: Vec<ServerRow>,
    pub tab: servers_page::ServerList,
    pub search: String,
    pub selected: Option<usize>,

    // mods / presets
    pub preset_open: bool,
    pub mod_search: String,
    pub local_path: String,
    pub local_open: bool,
    pub mod_list: Vec<mods_page::ModEntry>,
    pub presets: Vec<PresetInfo>,
    pub active_preset: Option<String>,
    pub preset_new_name: String,

    // news
    pub news: Option<NewsCache>,
    pub news_post: Option<NewsPost>,
    pub news_page_idx: u32,
    pub news_pending: bool,

    // runtime
    pub log: Vec<String>,
    rx: mpsc::Receiver<GuiEvent>,
    tx: mpsc::Sender<GuiEvent>,
    pub running: bool,
    pub game_pid: Option<u32>,
    pub be_status: String,
}

pub const BG: egui::Color32 = egui::Color32::from_rgb(0x0A, 0x0A, 0x0A);
pub const PANEL: egui::Color32 = egui::Color32::from_rgb(0x05, 0x05, 0x05);
pub const PANEL2: egui::Color32 = egui::Color32::from_rgb(0x13, 0x13, 0x13);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(0xE6, 0xE6, 0xE6);
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(0x9A, 0x9A, 0x9A);
pub const RED: egui::Color32 = egui::Color32::from_rgb(0xB2, 0x00, 0x00);
pub const RED_HOVER: egui::Color32 = egui::Color32::from_rgb(0xD8, 0x00, 0x00);
pub const ROW_HOVER: egui::Color32 = egui::Color32::from_rgb(0x10, 0x14, 0x10);
pub const RAIL_W: f32 = 236.0;
pub const BANNER_H: f32 = 120.0;

static ACTIVE_ACCENT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub(crate) fn current_accent() -> pages::AccentTheme {
    pages::AccentTheme::from_index(ACTIVE_ACCENT.load(std::sync::atomic::Ordering::Relaxed) as usize)
}

pub(crate) fn set_accent(ctx: &egui::Context, theme: pages::AccentTheme) {
    ACTIVE_ACCENT.store(theme.index() as u8, std::sync::atomic::Ordering::Relaxed);
    apply_theme(ctx);
}

pub(crate) fn accent() -> egui::Color32 {
    current_accent().primary()
}

pub(crate) fn accent_hover() -> egui::Color32 {
    current_accent().hover()
}

pub(crate) fn accent_border() -> egui::Color32 {
    current_accent().border()
}

pub(crate) fn accent_link() -> egui::Color32 {
    current_accent().link()
}

use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke};

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

fn texture(ctx: &egui::Context, name: &'static str, bytes: &[u8]) -> egui::TextureHandle {
    let id = egui::Id::new(("launcher_image", name));
    if let Some(t) = ctx.data_mut(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return t;
    }
    if bytes.is_empty() {
        let fallback = egui::ColorImage::new([1, 1], Color32::TRANSPARENT);
        return ctx.load_texture(name, fallback, egui::TextureOptions::NEAREST);
    }
    let image = match image::load_from_memory(bytes)
        .or_else(|_| image::load_from_memory(include_bytes!("../assets/icon.png")))
    {
        Ok(img) => img.to_rgba8(),
        Err(_) => {
            let fallback = egui::ColorImage::new([1, 1], Color32::TRANSPARENT);
            return ctx.load_texture(name, fallback, egui::TextureOptions::NEAREST);
        }
    };
    let pixels = egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    );
    let tex = ctx.load_texture(name, pixels, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

pub(super) fn draw_icon(ui: &egui::Ui, tex: Option<&egui::TextureHandle>, r: Rect, tint: Color32) {
    if let Some(tex) = tex {
        ui.painter().image(
            tex.id(),
            r,
            Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
            tint,
        );
    }
}

fn icon(ui: &egui::Ui, name: &'static str, bytes: &[u8], r: Rect, tint: Color32) {
    let tex = texture(ui.ctx(), name, bytes);
    ui.painter().image(
        tex.id(),
        r,
        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
        tint,
    );
}

fn chevron(ui: &egui::Ui, c: egui::Pos2, open: bool, color: Color32) {
    let dy = if open { -3. } else { 3. };
    ui.painter().add(egui::Shape::line(
        vec![c + vec2(-5., -dy), c + vec2(0., dy), c + vec2(5., -dy)],
        Stroke::new(1.5_f32, color),
    ));
}

fn scene(ui: &egui::Ui, screen: Rect, tex: Option<&egui::TextureHandle>) {
    let Some(tex) = tex else {
        ui.painter().rect_filled(screen, 0., PANEL2);
        return;
    };
    // WPF UniformToFill keeps the scene centered at both aspect ratios.
    let size = tex.size_vec2();
    let scale = (screen.width() / size.x).max(screen.height() / size.y);
    let uv = Rect::from_center_size(pos2(0.5, 0.5), screen.size() / (size * scale));
    ui.painter().image(tex.id(), screen, uv, Color32::WHITE);
}

pub const STRIP_H: f32 = 46.0;
pub const ROW_H: f32 = 42.0;

pub fn apply_theme(ctx: &egui::Context) {
    let theme = current_accent();
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.faint_bg_color = PANEL2;
    v.extreme_bg_color = BG;
    v.selection.bg_fill = theme.primary().linear_multiply(0.5);
    v.selection.stroke = egui::Stroke::NONE;
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.weak_bg_fill = PANEL;
    v.widgets.hovered.weak_bg_fill = ROW_HOVER;
    v.widgets.active.weak_bg_fill = theme.primary().linear_multiply(0.35);
    v.widgets.inactive.weak_bg_fill = PANEL2;
    v.hyperlink_color = theme.link();
    ctx.set_visuals(v);
}

fn apply_system_fonts(
    ctx: &egui::Context,
    regular: Option<Vec<u8>>,
    bold_bytes: Option<Vec<u8>>,
) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(bytes) = regular {
        fonts
            .font_data
            .insert("Arial".into(), egui::FontData::from_owned(bytes));
        if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            fam.insert(0, "Arial".into());
        }
    }
    let mut bold = fonts.families[&egui::FontFamily::Proportional].clone();
    if let Some(bytes) = bold_bytes {
        fonts
            .font_data
            .insert("Arial Bold".into(), egui::FontData::from_owned(bytes));
        bold.insert(0, "Arial Bold".into());
    }
    fonts
        .families
        .insert(egui::FontFamily::Name("bold".into()), bold);
    ctx.set_fonts(fonts);
}

impl LauncherApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        cmd: &crate::params::CommandParameters,
        paths: GamePaths,
        mut views: pages::Views,
        instance_guard: Option<crate::instance::InstanceGuard>,
    ) -> Self {
        set_accent(&cc.egui_ctx, views.accent_theme);
        // Keep the fixed rails and the server toolbar usable when resizing.
        cc.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::MinInnerSize(vec2(960., 520.)));
        let (tx, rx) = mpsc::channel();
        #[cfg(debug_assertions)]
        let captures = screenshots::Run::new();
        #[cfg(debug_assertions)]
        let offline = captures.is_some();
        #[cfg(not(debug_assertions))]
        let offline = false;

        let cmd_args = cmd.non_launcher_parameters.clone();
        let params_text = if cmd_args.is_empty() {
            String::new()
        } else {
            crate::params::join(&cmd_args)
        };
        views.show_log = cmd.dev_mode;
        views.params.set_command(!params_text.is_empty());
        let page = if cmd.connect_uri.is_some() {
            Page::Servers
        } else {
            pages::START_PAGES[views.default_page]
        };
        let watched = views.watched.clone();
        let safe_mode = cmd.safe_mode;
        let initial_log = if cmd.invalid_connect_uri {
            vec![
                "launcher-rs ready".into(),
                "Ignored invalid dayz:// link.".into(),
            ]
        } else {
            vec!["launcher-rs ready".into()]
        };

        let mut app = Self {
            #[cfg(debug_assertions)]
            captures,
            capture_mode: offline,
            ui_context: cc.egui_ctx.clone(),
            started_at: std::time::Instant::now(),
            frame_count: 0,
            steam_deferred: !offline,
            prerefresh_done: offline || safe_mode,
            startup_logged: false,
            base_warmup_started: false,
            bootstrap_done: false,
            art_done: false,
            deferred_fonts: None,
            _instance: instance_guard,
            update_checking: false,
            update_status: None,
            update_download: None,
            update_verifying: None,
            update_staged: None,
            update_error: None,
            update_auto_apply_at: None,
            update_install_on_close: false,
            update_auto_checked: false,
            update_launched: false,
            support_notice: None,
            icons: Icons::default(),
            cmd_args: cmd_args.clone(),
            cmd_use_be: cmd.use_battl_eye,
            session: session::Session::default(),
            safe_mode,
            pending_join: None,
            preparing: None,
            warmup: crate::warmup::WarmupController::default(),
            mod_watch: Default::default(),
            steam: steam::Steam::default(),
            desktop: desktop::Desktop::new(cc),
            downloads: downloads::DownloadTracker::default(),
            mod_graph_cache: crate::mod_graph::ModGraphCache::default(),
            mod_graph_report: crate::mod_graph::ModGraphReport::default(),
            mod_graph_scanning: false,
            mod_graph_open: false,
            mod_graph_notice: None,
            mod_graph_undo: None,
            mod_graph_conflict_menu: None,
            mod_graph_resolve_menu: false,
            pack_code_input: String::new(),
            pack_code_notice: None,
            cleaner_open: false,
            cleaner_scanning: false,
            cleaner_report: None,
            cleaner_selected: rustc_hash::FxHashSet::default(),
            cleaner_confirm: None,
            cleaner_busy: false,
            cleaner_notice: None,
            profiles: crate::profiles::ProfileStore::default(),
            profile_new_open: false,
            profile_new_name: String::new(),
            profile_link_preset: true,
            tweaks_menu: false,
            friends: friends::FriendsRadar::default(),
            intel: intel::ServerIntel::default(),
            watcher: watcher::SlotWatcher::default(),
            watch_auto_join: false,
            ping_probes: rustc_hash::FxHashMap::default(),
            ping_probing: rustc_hash::FxHashSet::default(),
            last_launched_server: None,
            active_session_start: None,
            compare_slots: [None, None],
            compare_open: false,
            updates_modal_open: false,
            mod_timestamps: rustc_hash::FxHashMap::default(),
            config_modal_open: false,
            config_modal_tab: 0,
            config_visual: crate::dayz_config::VisualConfig::default(),
            config_loaded_info: None,
            config_snapshots: Vec::new(),
            config_snapshot_name: String::new(),
            config_notice: None,
            config_restore_confirm: None,
            local_server_open: false,
            local_server_cfg: crate::local_server::LocalServerConfig::default(),
            local_server_dir: None,
            local_server_missions: Vec::new(),
            local_server_state: LocalServerState::Idle,
            local_server_stop_flag: None,
            local_server_thread: None,
            local_server_notice: None,
            local_server_reset_confirm: false,
            next_launch_be_override: None,
            pending_uri: (!offline).then(|| cmd.connect_uri.clone()).flatten(),
            session_be_events: Vec::new(),
            diagnosis: None,
            review: Default::default(),
            peers: if offline || safe_mode {
                Default::default()
            } else {
                review::discovery::Peers::restore()
            },
            views,
            status: status::SteamStatus::default(),
            browser: servers_page::Browser::default(),
            game_version: "…".into(),
            paths: paths.clone(),
            page,
            use_be: true,
            params_text,
            server_ip: String::new(),
            server_port: String::new(),
            direct_open: false,
            servers: Vec::new(),
            tab: servers_page::ServerList::Favorites,
            search: String::new(),
            selected: None,
            preset_open: false,
            mod_search: String::new(),
            local_path: String::new(),
            local_open: false,
            mod_list: Vec::new(),
            presets: Vec::new(),
            active_preset: None,
            preset_new_name: String::new(),
            news: None,
            news_post: None,
            news_page_idx: 1,
            news_pending: !offline,
            log: initial_log,
            rx,
            tx: tx.clone(),
            running: false,
            game_pid: None,
            be_status: "ready".into(),
        };

        if offline {
            #[cfg(debug_assertions)]
            typography::mark_warm();
            let reg = std::env::var_os("WINDIR").and_then(|d| {
                std::fs::read(std::path::PathBuf::from(d).join("Fonts/arial.ttf")).ok()
            });
            let bold = std::env::var_os("WINDIR").and_then(|d| {
                std::fs::read(std::path::PathBuf::from(d).join("Fonts/arialbd.ttf")).ok()
            });
            apply_system_fonts(&cc.egui_ctx, reg, bold);
            let decoded = art::load_and_decode(&paths.game_dir);
            app.install_art(&cc.egui_ctx, decoded);
            app.game_version = Self::game_version(&paths);
            let settings = Settings::load(&paths.game_dir);
            if app.params_text.is_empty() {
                app.params_text = settings.last_parameters.clone();
            }
            app.server_ip = settings.server_ip.clone();
            app.server_port = settings.server_port.clone();
            app.mod_list = mods_page::scan_mods(&paths.game_dir, None);
            mods_page::scan_watched(&mut app.mod_list, &watched, &paths.game_dir);
            app.presets = presets::load_presets(&presets::presets_folder());
            app.active_preset = mods_page::last_preset(&app.presets);
            app.news = news::load_cache(true);
            app.preload_servers();
            app.tab.refresh(&mut app);
            app.bootstrap_done = true;
            app.art_done = true;
            return app;
        }

        // Spawn all non-UI startup work concurrently. Avoid calling request_repaint()
        // from startup threads so they never preempt Frame 1's window-show breather.
        {
            let tx_f = tx.clone();
            std::thread::Builder::new()
                .name("fonts-load".into())
                .spawn(move || {
                    let read = |name: &str| {
                        std::env::var_os("WINDIR").and_then(|d| {
                            std::fs::read(std::path::PathBuf::from(d).join("Fonts").join(name)).ok()
                        })
                    };
                    let _ = tx_f.send(GuiEvent::FontsReady(read("arial.ttf"), read("arialbd.ttf")));
                })
                .ok();
        }
        {
            let tx_a = tx.clone();
            let game = paths.game_dir.clone();
            std::thread::Builder::new()
                .name("art-and-dwrite".into())
                .spawn(move || {
                    let decoded = std::thread::scope(|scope| {
                        let font_job = scope.spawn(typography::prewarm_standard);
                        let art_job = scope.spawn(|| art::load_and_decode(&game));
                        let _ = font_job.join();
                        art_job.join().unwrap_or_default()
                    });
                    crate::perf::mark(&crate::perf::ART_READY_MS);
                    let _ = tx_a.send(GuiEvent::ArtReady(decoded));
                })
                .ok();
        }
        {
            let tx_b = tx.clone();
            let paths_b = paths.clone();
            let cmd_empty = cmd_args.is_empty();
            std::thread::Builder::new()
                .name("bootstrap".into())
                .spawn(move || {
                    let game_version = Self::game_version(&paths_b);
                    let settings = Settings::load(&paths_b.game_dir);
                    let mut mod_list = mods_page::scan_mods_fast(&paths_b.game_dir, None);
                    mods_page::scan_watched(&mut mod_list, &watched, &paths_b.game_dir);
                    let presets = presets::load_presets(&presets::presets_folder());
                    let active_preset = mods_page::last_preset(&presets);
                    let news = news::load_cache(false);
                    let session = (!safe_mode).then(session::Session::load);
                    let intel = if safe_mode {
                        intel::ServerIntel::default()
                    } else {
                        intel::ServerIntel::load_from_disk()
                    };
                    let profiles = if safe_mode {
                        crate::profiles::ProfileStore::default()
                    } else {
                        crate::profiles::ProfileStore::load()
                    };
                    crate::perf::mark(&crate::perf::MODS_READY_MS);
                    let _ = tx_b.send(GuiEvent::BootstrapReady(Box::new(BootstrapData {
                        game_version,
                        params_text: if cmd_empty {
                            settings.last_parameters
                        } else {
                            String::new()
                        },
                        server_ip: settings.server_ip,
                        server_port: settings.server_port,
                        mod_list,
                        presets,
                        active_preset,
                        news,
                        session,
                        intel,
                        profiles,
                    })));
                })
                .ok();
        }
        {
            let tx2 = tx.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::Builder::new()
                .name("news-fetch".into())
                .spawn(move || {
                    crate::winproc::set_below_normal_priority();
                    let r = news::fetch_news(2);
                    let _ = tx2.send(GuiEvent::NewsFetched(r));
                    ctx.request_repaint();
                })
                .ok();
        }
        if let Some(guard) = &app._instance {
            let tx_ipc = tx.clone();
            let ctx_ipc = cc.egui_ctx.clone();
            guard.spawn_listener(move |cmd| {
                let _ = tx_ipc.send(GuiEvent::Ipc(cmd));
                ctx_ipc.request_repaint();
            });
        }
        app.preload_servers();
        app
    }

    fn install_art(
        &mut self,
        ctx: &egui::Context,
        decoded: Vec<(&'static str, egui::ColorImage)>,
    ) {
        for (name, pixels) in decoded {
            let id = egui::Id::new(("launcher_image", name));
            let tex = ctx.load_texture(name, pixels, egui::TextureOptions::LINEAR);
            ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
            self.icons.install(name, tex);
        }
        self.art_done = true;
    }

    pub fn push_log(&mut self, s: impl Into<String>) {
        self.log.push(s.into());
        if self.log.len() > 500 {
            self.log.drain(..100);
        }
    }

    pub(super) fn open_config_modal(&mut self) {
        self.config_modal_open = true;
        self.config_restore_confirm = None;
        self.config_notice = None;
        self.reload_config_modal();
    }

    pub(super) fn reload_config_modal(&mut self) {
        if let Some(docs) = crate::dayz_config::dayz_docs_dir() {
            match crate::dayz_config::load_visual_config(&docs) {
                Ok(loaded) => {
                    self.config_visual = loaded.config;
                    self.config_loaded_info = Some(loaded);
                }
                Err(e) => {
                    self.config_loaded_info = None;
                    self.config_notice = Some((e.to_string(), true));
                }
            }
        } else {
            self.config_loaded_info = None;
            self.config_notice = Some(("Could not locate Documents\\DayZ.".into(), true));
        }
        if let Some(snaps) = crate::dayz_config::snapshots_root() {
            self.config_snapshots = crate::dayz_config::list_snapshots(&snaps);
        } else {
            self.config_snapshots.clear();
        }
    }

    pub(super) fn open_local_server_modal(&mut self) {
        self.local_server_open = true;
        self.local_server_notice = None;
        self.local_server_reset_confirm = false;
        if let Some(sandbox) = crate::local_server::sandbox_root() {
            if matches!(self.local_server_state, LocalServerState::Idle) {
                self.local_server_cfg = crate::local_server::LocalServerConfig::load(&sandbox);
            }
        }
        let custom = self.local_server_cfg.custom_server_dir.clone();
        self.local_server_dir = custom
            .filter(|d| d.join(crate::locator::SERVER_EXE_64).is_file())
            .or_else(|| crate::locator::locate_server_dir(&self.paths.game_dir));
        self.local_server_missions = self
            .local_server_dir
            .as_deref()
            .map(crate::local_server::discover_missions)
            .unwrap_or_default();
        if !self.local_server_missions.is_empty()
            && !self
                .local_server_missions
                .iter()
                .any(|m| m.folder == self.local_server_cfg.mission)
        {
            self.local_server_cfg.mission = self.local_server_missions[0].folder.clone();
        }
        if !self.offline() {
            self.recompute_mod_graph();
        }
    }

    pub(super) fn start_local_server(&mut self) {
        if !matches!(self.local_server_state, LocalServerState::Idle) {
            return;
        }
        let Some(srv_dir) = self.local_server_dir.clone() else {
            self.local_server_notice = Some((
                "DayZServer_x64.exe not found. Install DayZ Server in Steam first.".into(),
                true,
            ));
            return;
        };
        let Some(sandbox) = crate::local_server::sandbox_root() else {
            self.local_server_notice = Some(("Could not resolve LOCALAPPDATA sandbox.".into(), true));
            return;
        };
        if let Err(e) = self.local_server_cfg.save(&sandbox) {
            self.local_server_notice = Some((format!("Could not save settings: {e}"), true));
            return;
        }
        let enabled_paths: Vec<String> = self
            .mod_list
            .iter()
            .filter(|m| m.enabled)
            .map(|m| m.path.clone())
            .collect();
        let abs_mods = if self.local_server_cfg.use_active_mods {
            crate::local_server::resolve_mod_paths(&self.paths.game_dir, &enabled_paths)
        } else {
            Vec::new()
        };
        let prep = match crate::local_server::prepare_launch(
            &srv_dir,
            &sandbox,
            &self.local_server_cfg,
            &abs_mods,
        ) {
            Ok(p) => p,
            Err(e) => {
                self.local_server_notice = Some((e.to_string(), true));
                return;
            }
        };
        let clamped_cfg = self.local_server_cfg.clone().clamped();
        let port = clamped_cfg.port;
        let query_port = clamped_cfg.query_port();
        let mut child = match std::process::Command::new(&prep.exe)
            .args(&prep.args)
            .current_dir(&srv_dir)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                self.local_server_notice = Some((format!("Failed to start DayZServer: {e}"), true));
                return;
            }
        };
        let pid = child.id();
        let stop_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = stop_flag.clone();
        let tx = self.tx.clone();
        let ctx = self.ui_context.clone();
        let handle = std::thread::Builder::new()
            .name("local-server-supervisor".into())
            .spawn(move || {
                let mut ready = false;
                let mut last_probe = std::time::Instant::now()
                    .checked_sub(Duration::from_secs(2))
                    .unwrap_or_else(std::time::Instant::now);
                loop {
                    if stop_bg.load(std::sync::atomic::Ordering::Relaxed) {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = tx.send(GuiEvent::LocalServerExited {
                            code: None,
                            user_stopped: true,
                        });
                        ctx.request_repaint();
                        break;
                    }
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            let _ = tx.send(GuiEvent::LocalServerExited {
                                code: status.code(),
                                user_stopped: false,
                            });
                            ctx.request_repaint();
                            break;
                        }
                        Ok(None) => {}
                        Err(_) => {
                            let _ = tx.send(GuiEvent::LocalServerExited {
                                code: None,
                                user_stopped: false,
                            });
                            ctx.request_repaint();
                            break;
                        }
                    }
                    if !ready && last_probe.elapsed() >= Duration::from_secs(1) {
                        last_probe = std::time::Instant::now();
                        if crate::local_server::probe_loopback_a2s(query_port) {
                            ready = true;
                            let _ = tx.send(GuiEvent::LocalServerReady(port));
                            ctx.request_repaint();
                        }
                    }
                    std::thread::sleep(Duration::from_millis(120));
                }
            })
            .ok();
        self.local_server_stop_flag = Some(stop_flag);
        self.local_server_thread = handle;
        self.local_server_state = LocalServerState::Starting {
            pid,
            port,
            query_port,
            started: std::time::Instant::now(),
        };
        self.local_server_notice = Some((
            format!("Starting DayZServer (PID {pid}) on port {port}… waiting for A2S ready."),
            false,
        ));
        self.push_log(format!(
            "Started local test server (PID {pid}) on 127.0.0.1:{port} (query {query_port})."
        ));
    }

    pub(super) fn stop_local_server(&mut self, wait_exit: bool) {
        if let Some(flag) = self.local_server_stop_flag.take() {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if wait_exit {
            if let Some(handle) = self.local_server_thread.take() {
                let _ = handle.join();
            }
            self.local_server_state = LocalServerState::Idle;
        } else if !matches!(self.local_server_state, LocalServerState::Idle) {
            self.local_server_notice = Some(("Stopping local server…".into(), false));
        }
    }

    pub(super) fn join_local_server(&mut self) {
        let port = match self.local_server_state {
            LocalServerState::Ready { port, .. } | LocalServerState::Starting { port, .. } => port,
            LocalServerState::Idle => self.local_server_cfg.clone().clamped().port,
        };
        if self.running {
            self.local_server_notice = Some(("A DayZ client launch is already active.".into(), true));
            return;
        }
        let with_mods = self.local_server_cfg.use_active_mods;
        self.next_launch_be_override = Some(!self.local_server_cfg.disable_battleye);
        self.local_server_open = false;
        self.launch_to(with_mods, Some(("127.0.0.1", port)), vec![], None);
        if !self.running {
            self.next_launch_be_override = None;
        }
    }

    pub(super) fn analyze_local_server_logs(&mut self, exit_code: Option<i32>) {
        let Some(sandbox) = crate::local_server::sandbox_root() else {
            return;
        };
        let profiles = sandbox.join("profiles");
        let mods: Vec<crate::diagnostics::ModHint> = self
            .mod_list
            .iter()
            .map(|m| crate::diagnostics::ModHint {
                name: m.display.clone(),
                steam_id: m.steam_id,
                path: m.path.clone(),
            })
            .collect();
        let game_dir = Some(self.paths.game_dir.clone());
        let tx = self.tx.clone();
        let ctx = self.ui_context.clone();
        std::thread::Builder::new()
            .name("server-diagnostics".into())
            .spawn(move || {
                let diag =
                    crate::diagnostics::analyze_server_logs(profiles, exit_code, mods, game_dir);
                let _ = tx.send(GuiEvent::DiagnosisReady(Box::new(diag)));
                ctx.request_repaint();
            })
            .ok();
    }

    pub(super) fn refresh_mod_timestamps(&mut self) {
        let Some(client) = self.steam.client.as_ref() else {
            return;
        };
        let ugc = client.ugc();
        self.mod_timestamps.clear();
        for m in &self.mod_list {
            if let Some(id) = m.steam_id {
                if let Some(info) = ugc.item_install_info(steamworks::PublishedFileId(id)) {
                    if info.timestamp > 0 {
                        self.mod_timestamps.insert(id, info.timestamp);
                    }
                }
            }
        }
    }
    pub(super) fn is_busy_for_auto_update(&self) -> bool {
        self.running
            || self.preparing.is_some()
            || self.downloads.active_count > 0
            || self.steam.activities() > 0
            || self.browser.mods
            || self.watcher.target.is_some()
            || matches!(
                self.local_server_state,
                LocalServerState::Starting { .. } | LocalServerState::Ready { .. }
            )
            || self.mod_graph_open
            || self.config_modal_open
            || self.cleaner_open
            || self.local_server_open
            || self.diagnosis.is_some()
    }

    pub(super) fn start_update_check(&mut self, manual: bool) {
        if self.update_checking || self.update_download.is_some() || self.update_verifying.is_some() {
            return;
        }
        self.update_checking = true;
        if manual {
            self.update_error = None;
        }
        let tx = self.tx.clone();
        let ctx = self.ui_context.clone();
        let cur = env!("CARGO_PKG_VERSION").to_owned();
        let auto_download = !manual || self.views.auto_update;
        let _ = std::thread::Builder::new()
            .name("update-check".into())
            .spawn(move || {
                crate::winproc::set_below_normal_priority();
                if !manual {
                    std::thread::sleep(Duration::from_secs(3));
                }
                let result = crate::updates::check_latest(&cur);
                let maybe_dl = match &result {
                    crate::updates::UpdateCheck::Available {
                        latest,
                        url,
                        assets,
                        ..
                    } if auto_download => Some((latest.clone(), url.clone(), assets.clone())),
                    _ => None,
                };
                let _ = tx.send(GuiEvent::Update(crate::updates::UpdateEvent::Checked {
                    result,
                    manual,
                }));
                ctx.request_repaint();
                if let Some((latest, url, assets)) = maybe_dl {
                    Self::run_update_stage(tx, ctx, latest, url, assets, manual);
                }
            });
    }

    pub(super) fn start_update_download(
        &mut self,
        latest: String,
        url: String,
        assets: crate::updates::ReleaseAssets,
        manual: bool,
    ) {
        if self.update_download.is_some() || self.update_verifying.is_some() {
            return;
        }
        self.update_error = None;
        let tx = self.tx.clone();
        let ctx = self.ui_context.clone();
        let _ = std::thread::Builder::new()
            .name("update-download".into())
            .spawn(move || {
                crate::winproc::set_below_normal_priority();
                Self::run_update_stage(tx, ctx, latest, url, assets, manual);
            });
    }

    fn run_update_stage(
        tx: mpsc::Sender<GuiEvent>,
        ctx: egui::Context,
        version: String,
        release_url: String,
        assets: crate::updates::ReleaseAssets,
        manual: bool,
    ) {
        let Some(updates_root) = crate::updates::updates_root_dir() else {
            let _ = tx.send(GuiEvent::Update(crate::updates::UpdateEvent::Failed {
                version,
                error: "LOCALAPPDATA is unavailable".into(),
                release_url,
                manual,
            }));
            ctx.request_repaint();
            return;
        };
        let Ok(current_exe) = std::env::current_exe() else {
            let _ = tx.send(GuiEvent::Update(crate::updates::UpdateEvent::Failed {
                version,
                error: "Could not locate current executable".into(),
                release_url,
                manual,
            }));
            ctx.request_repaint();
            return;
        };
        let ver_prog = version.clone();
        let tx_prog = tx.clone();
        let ctx_prog = ctx.clone();
        let staged_res = crate::updates::stage_release_update(
            &version,
            &release_url,
            &assets,
            &current_exe,
            &updates_root,
            |downloaded, total| {
                let _ = tx_prog.send(GuiEvent::Update(
                    crate::updates::UpdateEvent::Downloading {
                        version: ver_prog.clone(),
                        downloaded,
                        total,
                    },
                ));
                ctx_prog.request_repaint();
            },
        );
        let _ = tx.send(GuiEvent::Update(crate::updates::UpdateEvent::Verifying {
            version: version.clone(),
        }));
        ctx.request_repaint();
        match staged_res {
            Ok(staged) => {
                let recent_failed_attempt =
                    crate::updates::had_recent_failed_attempt(&updates_root, &staged.version);
                let _ = tx.send(GuiEvent::Update(crate::updates::UpdateEvent::Ready {
                    staged,
                    manual,
                    recent_failed_attempt,
                }));
            }
            Err(error) => {
                let _ = tx.send(GuiEvent::Update(crate::updates::UpdateEvent::Failed {
                    version,
                    error,
                    release_url,
                    manual,
                }));
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn apply_staged_update_now(&mut self, ctx: &egui::Context, relaunch: bool) {
        if self.update_launched {
            return;
        }
        let Some(staged) = self.update_staged.clone() else {
            return;
        };
        let (Some(updates_root), Ok(current_exe)) =
            (crate::updates::updates_root_dir(), std::env::current_exe())
        else {
            self.update_error = Some((
                "Could not determine updater paths".into(),
                staged.release_url,
            ));
            return;
        };
        self.warmup.cancel();
        self.stop_local_server(true);
        self.steam.save_partial_lists();
        self.intel
            .flush_notes_if_due(true, !self.safe_mode && !self.offline());
        if !self.safe_mode && !self.offline() {
            if let Some(bytes) = self.intel.snapshot_pop_bytes() {
                let _ = intel::save_pop_bytes(&bytes);
            }
        }
        self.save_session();
        // Release single-instance guard BEFORE spawning so the relaunched process acquires it cleanly.
        self._instance = None;
        match crate::updates::apply_staged_update(&staged, relaunch, &updates_root, &current_exe) {
            Ok(()) => {
                self.update_launched = true;
                self.update_auto_apply_at = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => {
                self.push_log(format!("Update install failed: {e}"));
                self.update_error = Some((e, staged.release_url));
            }
        }
    }

    fn shutdown_and_maybe_apply_update(&mut self) {
        self.warmup.cancel();
        self.stop_local_server(true);
        self.park_servers();
        self.steam.save_partial_lists();
        self.intel
            .flush_notes_if_due(true, !self.safe_mode && !self.offline());
        if !self.safe_mode && !self.offline() {
            if let Some(bytes) = self.intel.snapshot_pop_bytes() {
                let _ = intel::save_pop_bytes(&bytes);
            }
        }
        self.save_session();
        if !self.update_launched && self.update_install_on_close {
            if let (Some(staged), Some(updates_root), Ok(current_exe)) = (
                self.update_staged.take(),
                crate::updates::updates_root_dir(),
                std::env::current_exe(),
            ) {
                self._instance = None;
                self.update_launched = true;
                let _ =
                    crate::updates::apply_staged_update(&staged, false, &updates_root, &current_exe);
            }
        }
    }
}

impl eframe::App for LauncherApp {
    // Run the opt-in audit without click-throughs or hover artifacts from a
    // pointer that happens to be over the window. Ordinary builds keep all input.
    #[cfg(debug_assertions)]
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        if let Some(run) = self.captures.as_ref() {
            input
                .events
                .retain(|e| matches!(e, egui::Event::Screenshot { .. }));
            run.pointer(input);
        }
    }

    #[cfg(feature = "glow-backend")]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_and_maybe_apply_update();
    }
    #[cfg(not(feature = "glow-backend"))]
    fn on_exit(&mut self) {
        self.shutdown_and_maybe_apply_update();
    }
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let frame_start = std::time::Instant::now();
        self.frame_count = self.frame_count.wrapping_add(1);
        let is_first = self.frame_count == 1 && !self.offline();
        let mut ran_steam_this_frame = false;
        let art_was_done = self.art_done;
        if is_first {
            crate::perf::mark(&crate::perf::FIRST_FRAME_MS);
            // Let eframe show the window (post_rendering) and process Win32
            // messages cleanly before Frame 2 drains background events.
            ctx.request_repaint_after(Duration::from_millis(40));
        } else if self.frame_count == 2 && !self.offline() {
            if self.steam_deferred {
                ctx.request_repaint_after(Duration::from_millis(30));
            }
        } else if self.steam_deferred {
            self.steam_deferred = false;
            ran_steam_this_frame = true;
            let t = std::time::Instant::now();
            let _ = self.steam.connect();
            tracing::info!("steam.connect took {:?}", t.elapsed());
            crate::perf::mark(&crate::perf::STEAM_INIT_MS);
            self.update_ownership();
            if self.bootstrap_done {
                mods_page::merge_steam_workshop(self);
            }
            if let Some(client) = self.steam.client.clone() {
                if self.friends.poll(&client, true) {
                    self.browser.bump_rev();
                    if self.tab == servers_page::ServerList::Friends {
                        self.merge_friend_servers();
                    }
                }
            }
            if self.page == Page::Servers && self.tab.public() {
                self.warm_lists(false);
            }
        }
        if !is_first {
            let fast_pump = self.preparing.is_some()
                || (self.browser.mods && self.review.result.is_none());
            for (id, folder) in self.steam.poll(ctx, fast_pump) {
                mods_page::installed(&mut self.mod_list, id, folder);
                self.sync_mod_graph(true);
                self.push_log(format!("Workshop item {id} installed."));
            }
            for error in self.steam.download_errors(self.preparing.as_ref()) {
                self.fail(error);
            }
            if !self.offline() {
                if let Some(client) = self.steam.client.clone() {
                    if self.friends.poll(&client, false) {
                        self.browser.bump_rev();
                        if self.tab == servers_page::ServerList::Friends {
                            self.merge_friend_servers();
                        }
                    }
                    let dl_ids = self
                        .steam
                        .active_download_ids()
                        .into_iter()
                        .chain(self.mod_list.iter().filter_map(|m| m.steam_id));
                    self.downloads
                        .poll(&client, dl_ids, self.preparing.is_some() || self.page == Page::Mods);
                    if self.downloads.has_activity() {
                        ctx.request_repaint_after(Duration::from_millis(250));
                    }
                }
                self.watcher.tick(&self.steam.engine, &self.tx, ctx);
                self.intel
                    .flush_notes_if_due(false, !self.safe_mode && !self.offline());
                if !self.steam_deferred && self.bootstrap_done {
                    if let Some(uri) = self.pending_uri.take() {
                        let mut row = self.direct_row(uri.ip, uri.port);
                        if let Some(q) = uri.query_port {
                            row.query = format!("{}:{q}", row.ip);
                        }
                        self.page = Page::Servers;
                        self.begin_join(row);
                    }
                }
            }
        }
        if self.page != Page::Servers && self.browser.mods {
            self.browser.mods = false;
            self.review.automatic = false;
            self.review.target = None;
            self.review.row = None;
            self.review.password.clear();
        }
        if !is_first {
            self.drain_events(ctx);
            if !ran_steam_this_frame && (art_was_done || !self.art_done) {
                if let Some((regular, bold)) = self.deferred_fonts.take() {
                    let t = std::time::Instant::now();
                    apply_system_fonts(ctx, regular, bold);
                    tracing::info!("apply_system_fonts took {:?}", t.elapsed());
                }
            } else if self.deferred_fonts.is_some() {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            self.poll_preflight(ctx);
        }
        if let Some(deadline) = self.update_auto_apply_at {
            if self.is_busy_for_auto_update() {
                self.update_auto_apply_at = None;
                self.update_install_on_close = true;
            } else if std::time::Instant::now() >= deadline {
                self.apply_staged_update_now(ctx, true);
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        if !self.prerefresh_done
            && !self.steam_deferred
            && self.steam.client.is_some()
            && self.steam.catalogs.len() >= catalog::PUBLIC.len()
        {
            if self.started_at.elapsed() >= Duration::from_millis(100) {
                self.prerefresh_done = true;
                self.warm_lists_background();
            } else {
                ctx.request_repaint_after(Duration::from_millis(25));
            }
        }
        if !self.startup_logged
            && (self.offline()
                || (self.bootstrap_done
                    && self.art_done
                    && !self.steam_deferred
                    && self.steam.catalogs.len() >= catalog::PUBLIC.len()))
        {
            self.startup_logged = true;
            let summary = crate::perf::startup_summary();
            tracing::info!("{summary}");
            self.push_log(summary);
        }
        if self.startup_logged
            && !self.base_warmup_started
            && self.views.fast_join
            && !self.safe_mode
            && !self.offline()
        {
            self.base_warmup_started = true;
            self.warmup.prewarm_base_game_async(self.paths.game_dir.clone());
        }
        if self.page == Page::Mods
            && self.preparing.is_none()
            && !self.offline()
            && self
                .mod_watch
                .changed(ctx, &self.views.watched, &self.paths.game_dir)
        {
            mods_page::refresh(self);
        }
        #[cfg(debug_assertions)]
        if let Some(mut run) = self.captures.take() {
            run.tick(ctx, self);
            self.captures = Some(run);
        }
        if self.page == Page::Mods && ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            mods_page::refresh(self);
        }
        if ctx.input(|i| {
            i.key_pressed(egui::Key::F12)
                || (i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::L))
        }) {
            self.views.show_log = !self.views.show_log;
        }
        if ctx.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::P)) {
            self.views.perf_hud = !self.views.perf_hud;
            if !self.safe_mode && !self.offline() {
                self.views.save();
            }
        }
        if self.running {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        let screen = ctx.screen_rect();
        let (w, h) = (screen.width(), screen.height());
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG))
            .show(ctx, |ui| {
                scene(ui, screen, self.icons.scene.as_ref());
                self.rail(ui, h);
                self.banner(ui, w);
                let body = rect(RAIL_W, BANNER_H, w - RAIL_W, h - BANNER_H - STRIP_H);
                let mut content = ui.child_ui_with_id_source(
                    body,
                    egui::Layout::top_down(egui::Align::Min),
                    self.page.label(),
                );
                content.set_clip_rect(body);
                if self.preparing.is_some() {
                    content.set_enabled(false);
                }
                content.spacing_mut().item_spacing.y = 0.;
                widgets::scroll(&mut content);
                if self.page != Page::Mods {
                    widgets::shade(&content, body, 119);
                }
                match self.page {
                    Page::Mods => mods_page::ui(&mut content, self),
                    Page::Servers => servers_page::ui(&mut content, self),
                    Page::News => news_page::ui(&mut content, self),
                    Page::Parameters => pages::parameters(&mut content, self),
                    Page::Dlc => pages::dlc(&mut content, self),
                    Page::BattlEye => pages::battleye(&mut content, self),
                    Page::Options => pages::options(&mut content, self),
                }
                let footer = rect(RAIL_W, h - STRIP_H, w - RAIL_W, STRIP_H);
                ui.painter().rect_filled(footer, 0., Color32::BLACK);
                let mut loaded = 0;
                let mut pending = 0;
                for m in self.mod_list.iter().filter(|m| m.enabled) {
                    loaded += 1;
                    if m.path.starts_with("steam:") {
                        pending += 1;
                    }
                }
                let status = if let Some(job) = &self.preparing {
                    if self.downloads.active_count > 0 {
                        self.downloads
                            .footer_summary()
                            .unwrap_or_else(|| job.status())
                    } else {
                        job.status()
                    }
                } else if self.running {
                    if self.game_pid.is_none() {
                        if self.be_status == "closing" {
                            "Game closed. Waiting for BattlEye to exit…".to_owned()
                        } else {
                            format!("Starting DayZ – {}", self.be_status)
                        }
                    } else if self.use_be {
                        format!("Game running – BattlEye: {}", self.be_status)
                    } else {
                        "Game running".to_owned()
                    }
                } else if let Some(dl) = self.downloads.footer_summary() {
                    dl
                } else {
                    if self.steam.activities() > 0 {
                        format!("Workshop · {} pending items", self.steam.activities())
                    } else if self
                        .steam
                        .client
                        .as_ref()
                        .is_some_and(|c| !c.user().logged_on())
                    {
                        "Steam is offline".into()
                    } else if pending > 0 {
                        format!("{loaded} selected · {pending} pending Workshop downloads")
                    } else {
                        self.status.message().map(str::to_owned).unwrap_or_else(|| {
                            format!("{} mods found – {loaded} loaded", self.mod_list.len())
                        })
                    }
                };
                widgets::text(
                    ui,
                    261.,
                    footer.center().y - 1.,
                    status,
                    16.,
                    Color32::WHITE,
                );
                if let Some(target) = self.watcher.target.clone() {
                    let sname: String = target
                        .row
                        .display_name()
                        .unwrap_or(&target.row.ip)
                        .chars()
                        .take(24)
                        .collect();
                    let cy = footer.center().y - 1.;
                    match target.state {
                        watcher::WatchState::Watching => {
                            let counts = match target.last_players {
                                Some((p, m)) => format!("{p}/{m}"),
                                None => "…".to_owned(),
                            };
                            let age = target
                                .last_reply
                                .or(target.last_probe)
                                .map(|t| format!(" · {}s ago", t.elapsed().as_secs()))
                                .unwrap_or_default();
                            let msg = format!("Watching {sname}: {counts}{age}");
                            if widgets::button(
                                ui,
                                rect(w - 86., cy - 12., 64., 24.),
                                "Stop",
                                false,
                            ) {
                                self.watcher.stop();
                            }
                            ui.painter().display_text(
                                pos2(w - 96., cy),
                                Align2::RIGHT_CENTER,
                                msg,
                                FontId::proportional(13.),
                                MUTED,
                            );
                        }
                        watcher::WatchState::SlotOpened {
                            players,
                            max_players,
                        } => {
                            let msg = format!("Slot open! {sname} ({players}/{max_players})");
                            if widgets::button(
                                ui,
                                rect(w - 94., cy - 12., 72., 24.),
                                "Dismiss",
                                false,
                            ) {
                                self.watcher.stop();
                            }
                            if widgets::button(
                                ui,
                                rect(w - 166., cy - 12., 66., 24.),
                                "Join",
                                true,
                            ) {
                                let row = target.row.clone();
                                self.watcher.stop();
                                self.page = Page::Servers;
                                self.begin_join(row);
                            }
                            ui.painter().display_text(
                                pos2(w - 176., cy),
                                Align2::RIGHT_CENTER,
                                msg,
                                FontId::proportional(13.),
                                Color32::from_rgb(0x00, 0xFF, 0xAA),
                            );
                        }
                    }
                }
                if self.watcher.target.is_none() {
                    if let LocalServerState::Starting { port, .. }
                    | LocalServerState::Ready { port, .. } = self.local_server_state
                    {
                        let ready = matches!(self.local_server_state, LocalServerState::Ready { .. });
                        let cy = footer.center().y - 1.;
                        let msg = if ready {
                            format!("Local Server :{port} (Ready)")
                        } else {
                            format!("Local Server :{port} (Starting…)")
                        };
                        if widgets::button(ui, rect(w - 86., cy - 12., 64., 24.), "Stop", false) {
                            self.stop_local_server(false);
                        }
                        if widgets::button(ui, rect(w - 156., cy - 12., 64., 24.), "Open", false) {
                            self.open_local_server_modal();
                        }
                        ui.painter().display_text(
                            pos2(w - 166., cy),
                            Align2::RIGHT_CENTER,
                            msg,
                            FontId::proportional(13.),
                            if ready {
                                Color32::from_rgb(0x00, 0xE0, 0x90)
                            } else {
                                Color32::from_rgb(0xE0, 0xA8, 0x2E)
                            },
                        );
                    } else if let Some(staged) = self.update_staged.clone() {
                        let cy = footer.center().y - 1.;
                        if let Some(deadline) = self.update_auto_apply_at {
                            let secs = deadline
                                .saturating_duration_since(std::time::Instant::now())
                                .as_secs()
                                .saturating_add(1);
                            let msg = format!("Update v{} ready · installing in {secs}s", staged.version);
                            if widgets::button(ui, rect(w - 94., cy - 12., 74., 24.), "On Close", false) {
                                self.update_auto_apply_at = None;
                                self.update_install_on_close = true;
                            }
                            if widgets::button(ui, rect(w - 190., cy - 12., 90., 24.), "Install Now", true) {
                                self.apply_staged_update_now(ctx, true);
                            }
                            ui.painter().display_text(
                                pos2(w - 200., cy),
                                Align2::RIGHT_CENTER,
                                msg,
                                FontId::proportional(13.),
                                Color32::from_rgb(0x00, 0xE0, 0x90),
                            );
                        } else {
                            let msg = format!("Update v{} ready (installs on close)", staged.version);
                            if widgets::button(ui, rect(w - 110., cy - 12., 90., 24.), "Install Now", true) {
                                self.apply_staged_update_now(ctx, true);
                            }
                            ui.painter().display_text(
                                pos2(w - 120., cy),
                                Align2::RIGHT_CENTER,
                                msg,
                                FontId::proportional(13.),
                                Color32::from_rgb(0x00, 0xE0, 0x90),
                            );
                        }
                    } else if let Some(ver) = &self.update_verifying {
                        let cy = footer.center().y - 1.;
                        ui.painter().display_text(
                            pos2(w - 20., cy),
                            Align2::RIGHT_CENTER,
                            format!("Verifying update v{ver}…"),
                            FontId::proportional(12.5),
                            Color32::from_rgb(0xE0, 0xA8, 0x2E),
                        );
                    } else if let Some((ver, dl, total)) = &self.update_download {
                        let cy = footer.center().y - 1.;
                        let msg = if *total > 0 {
                            let pct = ((*dl as f64 / *total as f64) * 100.0).clamp(0.0, 100.0) as u64;
                            format!("Downloading update v{ver} ({pct}%)…")
                        } else {
                            format!("Downloading update v{ver}…")
                        };
                        ui.painter().display_text(
                            pos2(w - 20., cy),
                            Align2::RIGHT_CENTER,
                            msg,
                            FontId::proportional(12.5),
                            MUTED,
                        );
                    }
                }
                for i in 0..4 {
                    for j in 0..=i {
                        ui.painter().rect_filled(
                            rect(w - 4. - j as f32 * 3., h - 13. + i as f32 * 3., 2., 2.),
                            0.,
                            MUTED,
                        );
                    }
                }
                pages::overlays(ui, self, w, h);
                if self.preparing.is_none() {
                    let hovered_drop = ctx.input(|i| !i.raw.hovered_files.is_empty());
                    if hovered_drop {
                        let msg = if self.browser.mods && self.page == Page::Servers {
                            "Drop .html, .preset2, or .txt mod list to import into Server Join Review"
                        } else {
                            "Drop .html, .preset2, or .txt mod list to import into Mods"
                        };
                        egui::Area::new(egui::Id::new("drag-drop-overlay"))
                            .fixed_pos(pos2(0., 0.))
                            .movable(false)
                            .order(egui::Order::Foreground)
                            .show(ctx, |ui| {
                                let (area, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                                widgets::shade(ui, area, 190);
                                let card = Rect::from_center_size(
                                    area.center(),
                                    vec2(560_f32.min(w - 48.), 120.),
                                );
                                ui.painter().rect_filled(card, 0., Color32::from_gray(18));
                                widgets::border(ui, card, accent());
                                ui.painter().display_text(
                                    card.center(),
                                    Align2::CENTER_CENTER,
                                    msg,
                                    FontId::proportional(15.5),
                                    Color32::WHITE,
                                );
                            });
                    }
                    let dropped = ctx.input(|i| i.raw.dropped_files.clone());
                    if let Some(path) = dropped.into_iter().find_map(|f| f.path) {
                        if self.browser.mods && self.page == Page::Servers {
                            self.import_server_list_from_path(&path);
                        } else {
                            mods_page::import_mods_from_path(self, &path);
                            self.page = Page::Mods;
                        }
                    }
                }
                if self.views.perf_hud {
                    self.draw_perf_hud(ui, w, h);
                }
            });
        crate::perf::record_frame_us(frame_start.elapsed().as_micros() as u64);
    }
}

impl LauncherApp {
    fn draw_perf_hud(&self, ui: &egui::Ui, _w: f32, h: f32) {
        use std::sync::atomic::Ordering::Relaxed;
        let frame_us = crate::perf::FRAME_US_EMA.load(Relaxed);
        let frame_ms = frame_us as f32 / 1000.0;
        let fps = if frame_us > 0 {
            (1_000_000.0 / frame_us as f32).min(999.0)
        } else {
            0.0
        };
        let ram_mb = crate::winproc::working_set_bytes().unwrap_or(0) as f32 / (1024.0 * 1024.0);
        let sent = crate::perf::UDP_SENT.load(Relaxed);
        let recv = crate::perf::UDP_RECV.load(Relaxed);
        let inflight = crate::perf::UDP_INFLIGHT.load(Relaxed);
        let filter_us = crate::perf::FILTER_US.load(Relaxed);
        let hash_bytes = crate::perf::HASH_BYTES.load(Relaxed);
        let hash_us = crate::perf::HASH_US.load(Relaxed);
        let hash_gbs = if hash_us > 0 {
            (hash_bytes as f64 / 1e9) / (hash_us as f64 / 1e6)
        } else {
            0.0
        };
        let box_r = rect(RAIL_W + 10., h - STRIP_H - 152., 256., 86.);
        let p = ui.painter();
        p.rect_filled(box_r, 0., Color32::from_black_alpha(225));
        p.rect_stroke(box_r, 0., Stroke::new(1_f32, accent()));
        let lines = [
            format!("UI  {frame_ms:.2} ms  ({fps:.0} fps)  RAM {ram_mb:.1} MB"),
            format!("UDP tx:{sent} rx:{recv} inflight:{inflight}"),
            format!("Filter {filter_us} us  Hash {hash_gbs:.2} GB/s"),
            crate::perf::startup_summary(),
        ];
        for (i, line) in lines.iter().enumerate() {
            p.text(
                pos2(box_r.left() + 8., box_r.top() + 14. + i as f32 * 18.),
                Align2::LEFT_CENTER,
                line,
                FontId::monospace(10.5),
                if i == 0 { TEXT } else { MUTED },
            );
        }
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
    fn banner(&mut self, ui: &mut egui::Ui, w: f32) {
        let p = ui.painter().clone();
        if ui
            .interact(
                rect(0., 0., w, BANNER_H),
                ui.id().with("drag"),
                Sense::drag(),
            )
            .drag_started()
        {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        draw_icon(
            ui,
            self.icons.logo.as_ref(),
            rect(48.5, 32., 150., 72.),
            Color32::WHITE,
        );
        for i in 0..3 {
            let r = rect(w - 108. + i as f32 * 36., 0., 36., 32.);
            let response = ui.interact(r, ui.id().with(("chrome", i)), Sense::click());
            if response.hovered() {
                p.rect_filled(r, 0., if i == 2 { RED } else { PANEL2 });
            }
            let c = r.center();
            let white = Color32::WHITE;
            match i {
                0 => {
                    p.rect_filled(Rect::from_center_size(c, vec2(16., 4.)), 0., white);
                }
                1 => {
                    let frame = Rect::from_center_size(c, vec2(15., 12.));
                    p.rect_stroke(frame, 0., Stroke::new(1_f32, white));
                    p.rect_filled(rect(c.x - 8., c.y - 6., 16., 4.), 0., white);
                }
                _ => {
                    for dx in [-6., 6.] {
                        p.line_segment(
                            [c + vec2(dx, -5.), c + vec2(-dx, 5.)],
                            Stroke::new(2.5_f32, white),
                        );
                    }
                }
            }
            if response.clicked() {
                if i == 0 {
                    self.desktop.minimize(ui.ctx(), self.views.tray);
                    continue;
                }
                ui.ctx().send_viewport_cmd(match i {
                    0 => egui::ViewportCommand::Minimized(true),
                    1 => egui::ViewportCommand::Maximized(
                        !ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false)),
                    ),
                    _ => egui::ViewportCommand::Close,
                });
            }
        }
        let options = rect(w - 220., 0., 104., 32.);
        let resp = ui.interact(options, ui.id().with("options"), Sense::click());
        if resp.hovered() {
            p.rect_filled(options, 0., PANEL2);
        }
        draw_icon(
            ui,
            self.icons.options.as_ref(),
            rect(w - 214., 8., 16., 16.),
            TEXT,
        );
        p.display_text(
            pos2(w - 193., 16.),
            Align2::LEFT_CENTER,
            "OPTIONS",
            FontId::proportional(14.),
            TEXT,
        );
        if resp.clicked() {
            self.views.options_menu = !self.views.options_menu;
        }
        pages::tabs(ui, self);
        p.rect_filled(
            rect(236., 118., w - 236., 1.),
            0.,
            Color32::from_rgba_premultiplied(204, 204, 204, 204),
        );
        p.rect_filled(
            rect(236., 119., w - 236., 1.),
            0.,
            Color32::from_black_alpha(50),
        );
        if self.page == Page::Mods && self.preparing.is_none() {
            mods_page::preset_menu(ui, self, w);
        }
    }

    fn update_ownership(&mut self) {
        if let Some(client) = &self.steam.client {
            self.views.owned = [1151700, 2968040, 3816030]
                .into_iter()
                .filter(|&id| client.apps().is_subscribed_app(steamworks::AppId(id)))
                .map(u64::from)
                .collect();
        }
    }
    pub(super) fn merge_friend_servers(&mut self) {
        let mut need_details = false;
        let friend_list = self.friends.servers.clone();
        for fs in friend_list {
            let port = if fs.game_port != 0 {
                fs.game_port as u32
            } else {
                fs.query_port as u32
            };
            let ip_s = fs.ip.to_string();
            if self.servers.iter().any(|r| r.ip == ip_s && r.port == port) {
                continue;
            }
            let mut row = self
                .browser
                .favorites
                .iter()
                .find(|r| r.ip == ip_s && r.port == port)
                .or_else(|| {
                    self.steam
                        .catalogs
                        .values()
                        .flat_map(|c| c.parked.iter())
                        .find(|r| r.ip == ip_s && r.port == port)
                })
                .cloned()
                .unwrap_or_else(|| ServerRow {
                    ip: ip_s.clone(),
                    port,
                    query: if fs.query_port != 0 {
                        format!("{ip_s}:{}", fs.query_port)
                    } else {
                        String::new()
                    },
                    ..Default::default()
                });
            if row.query.is_empty() && fs.query_port != 0 {
                row.query = format!("{ip_s}:{}", fs.query_port);
            }
            row.rebuild_index();
            row.fav = self.browser.is_fav(&row);
            if row.name.is_none() {
                need_details = true;
            }
            self.servers.push(row);
        }
        self.browser.bump_rev();
        if need_details && !self.offline() {
            servers_page::kick_detail_fetch(self);
        }
    }
    pub(super) fn recompute_mod_graph(&mut self) {
        let inputs: Vec<crate::mod_graph::ModScanInput> = self
            .mod_list
            .iter()
            .map(|m| crate::mod_graph::ModScanInput {
                path: m.path.clone(),
                display: m.display.clone(),
                enabled: m.enabled,
            })
            .collect();
        self.mod_graph_report = crate::mod_graph::analyze(&inputs, &self.mod_graph_cache);
    }
    pub(super) fn has_unscanned_mods(&self) -> bool {
        self.mod_list
            .iter()
            .any(|m| !m.path.starts_with("steam:") && !self.mod_graph_cache.contains_path(&m.path))
    }
    pub(super) fn sync_mod_graph(&mut self, rescan_if_missing: bool) {
        self.recompute_mod_graph();
        if rescan_if_missing && !self.offline() && self.has_unscanned_mods() {
            self.trigger_mod_graph_scan();
        }
    }
    pub(super) fn trigger_mod_graph_scan(&mut self) {
        if self.offline() || self.mod_graph_scanning {
            return;
        }
        let inputs: Vec<crate::mod_graph::ModScanInput> = self
            .mod_list
            .iter()
            .map(|m| crate::mod_graph::ModScanInput {
                path: m.path.clone(),
                display: m.display.clone(),
                enabled: m.enabled,
            })
            .collect();
        let game = self.paths.game_dir.clone();
        let prev = self.mod_graph_cache.clone();
        let tx = self.tx.clone();
        let ctx = self.ui_context.clone();
        self.mod_graph_scanning = true;
        std::thread::Builder::new()
            .name("mod-graph-scan".into())
            .spawn(move || {
                let cache = crate::mod_graph::scan_mods_parallel(&inputs, &game, &prev);
                let _ = tx.send(GuiEvent::ModGraphReady(cache));
                ctx.request_repaint();
            })
            .ok();
    }
    pub(super) fn start_disk_cleaner_scan(&mut self) {
        if self.cleaner_scanning {
            return;
        }
        self.cleaner_scanning = true;
        self.cleaner_notice = None;
        self.cleaner_confirm = None;
        let ws = crate::cleaner::workshop_root(&self.paths.game_dir);
        let subs = self.steam.subscriptions();
        let enabled_ids: Vec<u64> = self
            .mod_list
            .iter()
            .filter(|m| m.enabled)
            .filter_map(|m| m.steam_id)
            .collect();
        let presets = self.presets.clone();
        let default_preset =
            Some(presets::default_preset_path(&presets::presets_folder()));
        let server_mods_dir = session::path("server-mods-v1");
        let known_names: rustc_hash::FxHashMap<u64, String> = self
            .mod_list
            .iter()
            .filter_map(|m| Some((m.steam_id?, m.display.clone())))
            .collect();
        let tx = self.tx.clone();
        let ctx = self.ui_context.clone();
        std::thread::Builder::new()
            .name("workshop-disk-scan".into())
            .spawn(move || {
                let refs = crate::cleaner::collect_referenced_ids(
                    &enabled_ids,
                    &presets,
                    default_preset.as_deref(),
                    server_mods_dir.as_deref(),
                );
                let report = crate::cleaner::scan_workshop_disk(
                    ws,
                    subs.as_ref(),
                    &refs,
                    &known_names,
                );
                let _ = tx.send(GuiEvent::DiskScanReady(Box::new(report)));
                ctx.request_repaint();
            })
            .ok();
    }
    pub(super) fn run_diagnostics(&mut self, exit_code: Option<i32>, recent_only: bool) {
        let mods: Vec<crate::diagnostics::ModHint> = self
            .mod_list
            .iter()
            .map(|m| crate::diagnostics::ModHint {
                name: m.display.clone(),
                steam_id: m.steam_id,
                path: m.path.clone(),
            })
            .collect();
        let be_events = if recent_only {
            std::mem::take(&mut self.session_be_events)
        } else {
            self.session_be_events.clone()
        };
        let game_dir = Some(self.paths.game_dir.clone());
        let tx = self.tx.clone();
        let ctx = self.ui_context.clone();
        std::thread::Builder::new()
            .name("crash-diagnostics".into())
            .spawn(move || {
                let diag =
                    crate::diagnostics::analyze_latest(exit_code, be_events, mods, game_dir, recent_only);
                let _ = tx.send(GuiEvent::DiagnosisReady(Box::new(diag)));
                ctx.request_repaint();
            })
            .ok();
    }
    fn rail(&mut self, ui: &mut egui::Ui, h: f32) {
        let pages = pages::START_PAGES;
        for (i, page) in pages.into_iter().enumerate() {
            let r = rect(0., 130. + 43. * i as f32, RAIL_W - 10., 43.);
            let response = ui.interact(r, ui.id().with(("rail", page.label())), Sense::click());
            if response.clicked() {
                let entering = page == Page::Servers && self.page != page;
                self.page = page;
                if entering {
                    self.tab.refresh(self);
                }
                if page == Page::Dlc {
                    self.update_ownership();
                }
                if page == Page::Mods && !self.offline() {
                    mods_page::refresh(self);
                }
                self.views.mod_actions = None;
                self.views.more = false;
                self.preset_open = false;
                self.local_open = false;
                if page == Page::News {
                    self.news_post = None;
                }
            }
            if ui.rect_contains_pointer(r) {
                ui.painter()
                    .rect_filled(r, 0., Color32::from_rgba_premultiplied(31, 31, 31, 31));
            }
            if page == self.page {
                ui.painter()
                    .rect_filled(rect(0., r.top(), 10., 43.), 0., accent());
            }
            ui.painter().display_text(
                pos2(
                    if matches!(page, Page::Parameters | Page::BattlEye) {
                        37.
                    } else {
                        38.
                    },
                    r.center().y - 0.5,
                ),
                Align2::LEFT_CENTER,
                page.label(),
                FontId::proportional(21.),
                if self.page == page {
                    accent_link()
                } else {
                    Color32::WHITE
                },
            );
        }
        let play = rect(20., h - 83., 168., 60.);
        let menu = rect(play.right(), play.top(), 32., 60.);
        let response = ui.interact(play, ui.id().with("play"), Sense::click());
        let more = ui.interact(menu, ui.id().with("play_menu"), Sense::click());
        for (r, hovered) in [(play, response.hovered()), (menu, more.hovered())] {
            ui.painter()
                .rect_filled(r, 0., if hovered { accent_hover() } else { accent() });
        }
        ui.painter().rect_stroke(
            play.shrink(0.5),
            0.,
            Stroke::new(1_f32, accent_border()),
        );
        ui.painter().display_text(
            play.center() - vec2(0., 1.),
            Align2::CENTER_CENTER,
            if self.preparing.is_some() {
                "CANCEL"
            } else if self.running && self.be_status == "closing" {
                "CLOSING"
            } else if self.running {
                "RUNNING"
            } else {
                "PLAY"
            },
            FontId::proportional(28.),
            Color32::WHITE,
        );
        chevron(ui, menu.center(), false, Color32::WHITE);
        if response.clicked() && self.preparing.is_some() {
            self.warmup.cancel();
            self.preparing = None;
            self.running = false;
            self.pending_join = None;
            self.push_log("Launch cancelled. Steam may finish outstanding downloads.");
        } else if response.clicked() && !self.running {
            self.launch(true);
        }
        if more.clicked() {
            self.views.play_menu = !self.views.play_menu;
        }
    }
}

impl LauncherApp {
    fn game_version(paths: &GamePaths) -> String {
        if let Some(version) = status::game_version(&paths.game_exe) {
            return version;
        }
        // Fall back to content metadata if the binary lacks a version resource.
        use std::io::Read;
        std::fs::File::open(paths.game_dir.join("dta").join("core.pbo"))
            .and_then(|file| {
                let mut header = Vec::new();
                file.take(4096).read_to_end(&mut header)?;
                Ok(header)
            })
            .ok()
            .and_then(|d| {
                let s = String::from_utf8_lossy(&d);
                s.split("version\0")
                    .nth(1)
                    .and_then(|v| v.split('\0').next())
                    .map(|v| v.to_string())
            })
            .unwrap_or_else(|| "Unknown".into())
    }

    fn launch(&mut self, with_mods: bool) {
        self.launch_to(with_mods, None, vec![], None);
    }
    fn fail(&mut self, message: impl Into<String>) {
        self.push_log(message);
        self.views.show_log = true;
    }
    fn launch_to(
        &mut self,
        with_mods: bool,
        server: Option<(&str, u16)>,
        subscriptions: Vec<u64>,
        setup: Option<&review::Requirements>,
    ) {
        if self.running {
            self.fail("A launch is already in progress.");
            return;
        }
        if !executor::find_game_processes().is_empty() {
            self.fail("DayZ is already running. Close it before starting a new session.");
            return;
        }
        // Use a temporary server order. The player's active preset stays untouched.
        let selected = if let Some(req) = setup {
            if !req.ready() {
                return self.fail("Incomplete server order.");
            }
            req.items
                .iter()
                .filter_map(|m| match (m.id, m.local_path.as_deref()) {
                    (Some(id), _) => Some(presets::AddonId::Steam(id)),
                    (None, Some(lp)) => Some(presets::AddonId::Local(lp.to_owned())),
                    _ => None,
                })
                .collect()
        } else if with_mods {
            self.mod_list
                .iter()
                .filter(|m| m.enabled)
                .map(|m| match m.steam_id {
                    Some(id) => presets::AddonId::Steam(id),
                    None => presets::AddonId::Local(m.path.clone()),
                })
                .collect()
        } else {
            vec![]
        };
        let mut params = crate::params::compose(
            if self.views.params.command_enabled() {
                &self.params_text
            } else {
                ""
            },
            self.views.params.arguments(),
            with_mods.then(Vec::new),
            server,
        );
        if setup.is_none() && server.is_some() && !self.review.password.is_empty() {
            params.retain(|p| !p.to_ascii_lowercase().starts_with("-password="));
            params.push(format!(
                "-password={}",
                std::mem::take(&mut self.review.password)
            ));
        }
        let selection =
            match crate::preflight::selection(&mut params, selected, &self.paths.game_dir) {
                Ok(v) => v,
                Err(e) => return self.fail(e.to_string()),
            };
        if self.views.fast_join && server.is_some() && !self.safe_mode {
            crate::params::apply_fast_join_flags(
                &mut params,
                crate::profiles::recommended_cpu_count(),
            );
        }
        if let (Some(req), Some((host, port))) = (setup, server) {
            // Do not carry another server's password from raw arguments or -par.
            params.retain(|arg| {
                !arg.split('=')
                    .next()
                    .is_some_and(|k| k.eq_ignore_ascii_case("-password"))
            });
            if !self.review.password.is_empty() {
                params.push(format!(
                    "-password={}",
                    std::mem::take(&mut self.review.password)
                ));
            }
            if !review::join::matches_setup(req, &selection, &params, host, port) {
                return self.fail("Launch parameters conflict with the server address or mod order. Check Parameters and any -par file.");
            }
        }
        if selection.is_empty() {
            match crate::preflight::arguments(params, &[], std::path::Path::new(".")) {
                Ok(args) => self.start_verified(args),
                Err(e) => self.fail(e.to_string()),
            }
            return;
        }
        let client = if selection
            .iter()
            .any(|m| matches!(m, presets::AddonId::Steam(_)))
        {
            match self.steam.connect() {
                Ok(client) => Some(client),
                Err(e) => return self.fail(e),
            }
        } else {
            None
        };
        let count = selection.len();
        match crate::preflight::Job::start(
            client,
            self.paths.game_dir.clone(),
            params,
            selection,
            subscriptions,
            Some(self.ui_context.clone()),
        ) {
            Ok(job) => {
                self.preparing = Some(job);
                self.running = true;
                self.push_log(format!("Preparing {count} mods before launch."));
                self.ui_context.request_repaint();
            }
            Err(e) => self.fail(e.to_string()),
        }
    }
    fn poll_preflight(&mut self, ctx: &egui::Context) {
        let Some(job) = self.preparing.as_ref() else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(2));
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Mod verification worker stopped unexpectedly.".into()),
        };
        let job_elapsed = job.elapsed();
        self.preparing = None;
        self.running = false;
        let game_already_running =
            job_elapsed >= Duration::from_millis(250) && !executor::find_game_processes().is_empty();
        match result {
            Ok(ready) if !game_already_running => {
                if let Some((row, selected)) = &mut self.pending_join {
                    if let Some(req) = selected.as_ref() {
                        if ready.workshop_order.as_ref().is_some_and(|ids| {
                            req.items
                                .iter()
                                .map(|item| item.id)
                                .eq(ids.iter().copied().map(Some))
                        }) {
                            if let Err(e) = review::remember(row, req) {
                                self.push_log(format!("Cannot save verified server mods: {e}"));
                            }
                        } else {
                            *selected = None;
                        }
                    }
                }
                mods_page::apply_downloads(&mut self.mod_list, &ready.folders);
                self.sync_mod_graph(true);
                if self.views.fast_join && !self.safe_mode && !self.offline() {
                    let mut ordered_folders: Vec<std::path::PathBuf> = ready
                        .workshop_order
                        .as_ref()
                        .map(|order| {
                            order
                                .iter()
                                .filter_map(|id| ready.folders.get(id))
                                .map(std::path::PathBuf::from)
                                .collect()
                        })
                        .unwrap_or_else(|| {
                            ready.folders.values().map(std::path::PathBuf::from).collect()
                        });
                    for arg in &ready.args {
                        if let Some(list) = arg.strip_prefix("-mod=") {
                            for p in list.split(';').filter(|p| !p.is_empty()) {
                                let pb = self.paths.game_dir.join(p);
                                if !ordered_folders.iter().any(|existing| existing == &pb) {
                                    ordered_folders.push(pb);
                                }
                            }
                        }
                    }
                    self.warmup
                        .prewarm_async(self.paths.game_dir.clone(), ordered_folders);
                }
                self.start_verified(ready.args);
            }
            other => {
                self.pending_join = None;
                self.fail(
                    other
                        .err()
                        .unwrap_or_else(|| "DayZ is already running.".into()),
                );
            }
        }
    }
    fn start_verified(&mut self, params: Vec<String>) {
        let use_be = self.next_launch_be_override.take().unwrap_or(self.use_be)
            && !parameters_contains_server(&params);
        tracing::info!(
            "Launch requested: BattlEye={use_be}, arguments={}, server selected={}",
            params.len(),
            params.iter().any(|p| p.starts_with("-connect="))
        );
        self.push_log(format!("Launching game (BE={use_be})"));
        self.watcher.stop();
        self.session_be_events.clear();
        self.running = true;
        self.be_status = "starting".into();
        let paths = self.paths.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || launch_worker(paths, params, use_be, tx));
        self.save_session();
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        let mut repaint = false;
        while let Ok(ev) = self.rx.try_recv() {
            repaint = true;
            match ev {
                GuiEvent::Be(BeEvent::Status(s)) => {
                    self.be_status = format!("{:?}", s);
                    self.push_log(format!("BE: {:?}", s));
                    self.session_be_events.push((s, None));
                    if self.session_be_events.len() > 64 {
                        self.session_be_events.drain(..16);
                    }
                }
                GuiEvent::Be(BeEvent::StatusWithMessage(s, m)) => {
                    self.be_status = format!("{:?}", s);
                    self.push_log(format!("BE {:?}: {}", s, m));
                    self.session_be_events.push((s, Some(m)));
                    if self.session_be_events.len() > 64 {
                        self.session_be_events.drain(..16);
                    }
                }
                GuiEvent::Be(BeEvent::GameLaunched) => {
                    self.push_log("BE: launching game".to_string())
                }
                GuiEvent::Be(BeEvent::Eof) => self.push_log("BE: status stream closed".to_string()),
                GuiEvent::Requirements(g, row, mut result) => {
                    self.browser
                        .card_cache
                        .remove(&(row.ip.clone(), row.port));
                    if g == self.review.generation
                        && self.review.target.is_some()
                        && self.browser.mods
                        && self.page == Page::Servers
                    {
                        self.review.row = Some(*row);
                        if let Ok(req) = result.as_mut() {
                            review::resolve_local_mods(req, &self.mod_list);
                        }
                        if let Err(e) = &result {
                            self.push_log(format!("Server requirements: {e}"))
                        }
                        self.review.pending_subscriptions = result
                            .as_ref()
                            .map(|req| self.subscription_ids(req))
                            .unwrap_or_default();
                        if let Ok(req) = &result {
                            if req.ready() && !self.offline() {
                                crate::integrity::prewarm_db();
                                mods_page::merge_steam_workshop(self);
                                if let Some(client) = &self.steam.client {
                                    let ids: Vec<u64> =
                                        req.items.iter().filter_map(|m| m.id).collect();
                                    let warmup_ids = ids.clone();
                                    crate::preflight::prewarm_versions(client, ids);
                                    if self.views.fast_join && !self.safe_mode {
                                        self.warmup.prewarm_workshop_async(
                                            self.paths.game_dir.clone(),
                                            client.clone(),
                                            warmup_ids,
                                        );
                                    }
                                }
                                let missing_ids: Vec<u64> =
                                    self.missing(req).into_iter().collect();
                                if !missing_ids.is_empty() {
                                    self.review.estimate_loading = true;
                                    self.review.estimate = None;
                                    let client = self.steam.connect().ok();
                                    let game_dir = self.paths.game_dir.clone();
                                    let tx_e = self.tx.clone();
                                    let ctx_e = self.ui_context.clone();
                                    let _ = std::thread::Builder::new()
                                        .name("missing-sizes".into())
                                        .spawn(move || {
                                            let sizes = telemetry::query_missing_sizes(
                                                client.as_ref(),
                                                &missing_ids,
                                            );
                                            let (free_bytes, drive_label) =
                                                telemetry::disk_free_space(&game_dir);
                                            let _ = tx_e.send(GuiEvent::DownloadEstimate(
                                                g,
                                                telemetry::DownloadEstimate {
                                                    sizes,
                                                    free_bytes,
                                                    drive_label,
                                                },
                                            ));
                                            ctx_e.request_repaint();
                                        });
                                }
                            }
                        }
                        self.review.result = Some(result);
                        self.review.confirm = false;
                    }
                }
                GuiEvent::DownloadEstimate(g, est) => {
                    if g == self.review.generation {
                        self.review.estimate = Some(est);
                        self.review.estimate_loading = false;
                    }
                }
                GuiEvent::PingProbeReady(key, res) => {
                    self.ping_probing.remove(&key);
                    self.ping_probes.insert(key, res);
                }
                GuiEvent::LocalServerReady(port) => {
                    if let LocalServerState::Starting {
                        pid,
                        query_port,
                        started,
                        ..
                    } = self.local_server_state
                    {
                        self.local_server_state = LocalServerState::Ready {
                            pid,
                            port,
                            query_port,
                            started,
                        };
                        self.local_server_notice = Some((
                            format!("Local server is ready on 127.0.0.1:{port}."),
                            false,
                        ));
                        self.push_log(format!("Local test server is ready on 127.0.0.1:{port}."));
                        if self.local_server_cfg.auto_join && !self.running {
                            self.join_local_server();
                        }
                    }
                }
                GuiEvent::LocalServerExited { code, user_stopped } => {
                    self.local_server_state = LocalServerState::Idle;
                    self.local_server_stop_flag = None;
                    if let Some(handle) = self.local_server_thread.take() {
                        let _ = handle.join();
                    }
                    if user_stopped {
                        self.local_server_notice =
                            Some(("Local test server stopped cleanly.".into(), false));
                        self.push_log("Local test server stopped.");
                    } else {
                        self.local_server_notice = Some((
                            format!("Local test server exited (code {code:?})."),
                            code != Some(0),
                        ));
                        self.push_log(format!("Local test server exited with code {code:?}."));
                        if !self.offline() && code != Some(0) {
                            self.analyze_local_server_logs(code);
                        }
                    }
                }
                GuiEvent::ArtReady(decoded) => {
                    let t = std::time::Instant::now();
                    self.install_art(ctx, decoded);
                    tracing::info!("install_art upload took {:?}", t.elapsed());
                }
                GuiEvent::FontsReady(regular, bold) => {
                    if !self.art_done || self.steam_deferred {
                        self.deferred_fonts = Some((regular, bold));
                    } else {
                        let t = std::time::Instant::now();
                        apply_system_fonts(ctx, regular, bold);
                        tracing::info!("apply_system_fonts took {:?}", t.elapsed());
                    }
                }
                GuiEvent::BootstrapReady(data) => {
                    let data = *data;
                    self.game_version = data.game_version;
                    if self.params_text.is_empty() {
                        self.params_text = data.params_text;
                    }
                    if self.server_ip.is_empty() {
                        self.server_ip = data.server_ip;
                        self.server_port = data.server_port;
                    }
                    self.mod_list = data.mod_list;
                    self.presets = data.presets;
                    self.active_preset = data.active_preset;
                    self.news = data.news;
                    self.intel = data.intel;
                    self.profiles = data.profiles;
                    self.browser.bump_rev();
                    if let Some(state) = data.session {
                        if let Some(be) = state.be {
                            self.use_be = be || self.cmd_use_be;
                        }
                        self.views.params.restore(&state.parameters);
                        if !state.last_host.is_empty() {
                            self.server_ip = state.last_host.clone();
                            self.server_port = state.last_port.clone();
                        }
                        if state.be.is_some() {
                            self.active_preset = state.preset.clone();
                            mods_page::add_local_paths(&mut self.mod_list, &state.local);
                            mods_page::select_ids(&mut self.mod_list, &state.enabled_mods);
                        }
                        if let Some(favorites) = state.favorites.as_ref() {
                            self.browser.favorites = favorites.clone();
                            self.browser.loaded = true;
                            self.browser.rebuild_fav_set();
                        }
                        self.session = state;
                    }
                    if !self.safe_mode && self.session.be.is_none() {
                        mods_page::apply_preset(self);
                    }
                    if !self.cmd_args.is_empty() {
                        self.views.params.set_command(true);
                    }
                    self.bootstrap_done = true;
                    if !self.offline() {
                        crate::integrity::prewarm_db();
                    }
                    if self.steam.client.is_some() {
                        mods_page::merge_steam_workshop(self);
                    }
                    let paths: Vec<String> = self.mod_list.iter().map(|m| m.path.clone()).collect();
                    let game = self.paths.game_dir.clone();
                    let tx_s = self.tx.clone();
                    let ctx_s = self.ui_context.clone();
                    std::thread::Builder::new()
                        .name("mod-signatures".into())
                        .spawn(move || {
                            crate::winproc::set_below_normal_priority();
                            let results = mods_page::check_signatures_batch(&game, paths);
                            let _ = tx_s.send(GuiEvent::SignaturesReady(results));
                            ctx_s.request_repaint();
                        })
                        .ok();
                    self.push_log(format!("bootstrap ready: {} mods", self.mod_list.len()));
                    self.trigger_mod_graph_scan();
                    if !self.offline() {
                        let _ = std::thread::Builder::new()
                            .name("update-cleanup".into())
                            .spawn(|| {
                                crate::winproc::set_below_normal_priority();
                                crate::updates::cleanup_old_updates(env!("CARGO_PKG_VERSION"));
                            });
                    }
                    if !self.update_auto_checked
                        && self.views.auto_update
                        && !self.safe_mode
                        && !self.offline()
                        && !crate::updates::is_current_exe_dev_build()
                    {
                        self.update_auto_checked = true;
                        self.start_update_check(false);
                    }
                }
                GuiEvent::SignaturesReady(results) => {
                    mods_page::apply_signatures(&mut self.mod_list, results);
                }
                GuiEvent::ModGraphReady(cache) => {
                    self.mod_graph_cache = cache;
                    self.mod_graph_scanning = false;
                    self.recompute_mod_graph();
                }
                GuiEvent::DiskScanReady(report) => {
                    self.cleaner_scanning = false;
                    self.cleaner_selected.retain(|id| {
                        report.items.iter().any(|it| {
                            it.id == *id && it.kind != crate::cleaner::CleanupKind::InUse
                        })
                    });
                    self.cleaner_report = Some(*report);
                }
                GuiEvent::DiskCleaned {
                    deleted,
                    reclaimed_bytes,
                    errors,
                } => {
                    self.cleaner_busy = false;
                    self.cleaner_confirm = None;
                    self.cleaner_selected.clear();
                    let size_txt = downloads::format_bytes(reclaimed_bytes);
                    self.cleaner_notice = Some(if errors.is_empty() {
                        format!("Deleted {deleted} leftover folders · reclaimed {size_txt}.")
                    } else {
                        format!(
                            "Deleted {deleted} folders ({size_txt}) · {} warnings (see log).",
                            errors.len()
                        )
                    });
                    for e in errors {
                        self.push_log(format!("Disk Cleaner: {e}"));
                    }
                    mods_page::refresh(self);
                    self.start_disk_cleaner_scan();
                }
                GuiEvent::Cached(list, book) => self.install_catalog(list, book),
                GuiEvent::ListRow(g, row) => self.list_row(g, row),
                GuiEvent::ListFinished(g, status) => self.finish_list(g, status),
                GuiEvent::Workshop(id, remove, result) => self.workshop_result(id, remove, result),
                GuiEvent::Log(s) => self.push_log(s),
                GuiEvent::Error(s) => self.fail(s),
                GuiEvent::Copied(result, add) => match result {
                    Ok(path) => {
                        if add {
                            self.session.local.push(path.clone());
                            mods_page::refresh(self);
                            self.save_session();
                        }
                        self.push_log(format!("Copied mod to {path}"));
                        self.views.show_log = true;
                    }
                    Err(e) => self.fail(format!("Copy failed: {e}")),
                },
                GuiEvent::GameSeen(pid) => {
                    self.push_log(format!("game running, pid {pid}"));
                    self.game_pid = Some(pid);
                    if self.use_be {
                        self.be_status = "game detected".into();
                    }
                    tracing::info!("Game process detected, pid {pid}");
                    if let Some((row, req)) = self.pending_join.take() {
                        if let Some(req) = req.filter(|r| r.ready() && !r.items.is_empty()) {
                            if let Err(e) = review::local::record_launch(&row, &req) {
                                self.push_log(format!("Cannot record last load order: {e}"));
                            }
                        }
                        self.last_launched_server = Some(row.clone());
                        self.active_session_start =
                            intel::key_for(&row).map(|k| (k, std::time::Instant::now()));
                        self.session.remember(row);
                        self.save_session();
                    }
                    match self.views.after_start {
                        1 => self.desktop.minimize(ctx, self.views.tray),
                        2 => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        _ => {}
                    }
                }
                GuiEvent::GameGone => {
                    self.push_log("game exited".to_string());
                    self.game_pid = None;
                    self.be_status = "closing".into();
                    tracing::info!("Game process ended");
                }
                GuiEvent::Exited(code) => {
                    self.push_log(format!("launcher chain exited: {code:?}"));
                    tracing::info!("Launch chain status: {code:?}");
                    self.running = false;
                    self.pending_join = None;
                    self.be_status = "ready".into();
                    let has_be_err = self.session_be_events.iter().any(|(s, _)| s.is_error());
                    if let Some((key, started)) = self.active_session_start.take() {
                        self.intel.record_session(
                            key,
                            started.elapsed().as_secs(),
                            code != Some(0) || has_be_err,
                        );
                        self.intel
                            .flush_notes_if_due(true, !self.safe_mode && !self.offline());
                    }
                    if !self.offline() && (code != Some(0) || has_be_err) {
                        self.run_diagnostics(code, true);
                    } else {
                        self.session_be_events.clear();
                    }
                }
                GuiEvent::DiagnosisReady(diag) => {
                    self.diagnosis = Some(*diag);
                }
                GuiEvent::NewsFetched(Ok(cache)) => {
                    self.push_log(format!("news: {} posts", cache.posts.len()));
                    self.news_pending = false;
                    self.news = Some(cache);
                }
                GuiEvent::NewsFetched(Err(e)) => {
                    self.news_pending = false;
                    self.push_log(format!("news fetch failed: {e}"));
                    let cached = self.news.as_ref().map_or(0, |c| c.posts.len());
                    self.news_page_idx = self.news_page_idx.min(cached.div_ceil(10).max(1) as u32);
                }
                GuiEvent::Ipc(cmd) => {
                    self.desktop.restore_and_focus();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    if let crate::instance::IpcCommand::Connect(uri) = cmd {
                        self.push_log(format!(
                            "Received dayz:// link for {}:{}",
                            uri.ip, uri.port
                        ));
                        self.page = Page::Servers;
                        self.pending_uri = Some(uri);
                    }
                }
                GuiEvent::Update(ev) => match ev {
                    crate::updates::UpdateEvent::Checked { result, .. } => {
                        self.update_checking = false;
                        self.update_status = Some(result);
                    }
                    crate::updates::UpdateEvent::Downloading {
                        version,
                        downloaded,
                        total,
                    } => {
                        self.update_verifying = None;
                        self.update_download = Some((version, downloaded, total));
                    }
                    crate::updates::UpdateEvent::Verifying { version } => {
                        self.update_download = None;
                        self.update_verifying = Some(version);
                    }
                    crate::updates::UpdateEvent::Ready {
                        staged,
                        manual,
                        recent_failed_attempt,
                    } => {
                        self.update_download = None;
                        self.update_verifying = None;
                        self.update_error = None;
                        let ver = staged.version.clone();
                        let url = staged.release_url.clone();
                        self.push_log(format!("Update v{ver} downloaded and SHA-256 verified."));
                        self.update_staged = Some(staged);
                        if manual {
                            if !self.running && self.preparing.is_none() {
                                self.apply_staged_update_now(ctx, true);
                            } else {
                                self.update_install_on_close = true;
                            }
                        } else {
                            self.update_install_on_close = true;
                            if recent_failed_attempt {
                                self.update_error = Some((
                                    format!("Previous auto-update to v{ver} did not finish — click Update & Restart"),
                                    url,
                                ));
                            } else if !self.is_busy_for_auto_update() {
                                self.update_auto_apply_at =
                                    Some(std::time::Instant::now() + Duration::from_secs(8));
                            }
                        }
                    }
                    crate::updates::UpdateEvent::Failed {
                        version,
                        error,
                        release_url,
                        manual,
                    } => {
                        self.update_download = None;
                        self.update_verifying = None;
                        self.push_log(format!("Update v{version} failed: {error}"));
                        if manual {
                            self.update_error = Some((format!("v{version}: {error}"), release_url));
                        }
                    }
                },
                GuiEvent::LanProbed(gen, rows) => {
                    if self.tab == servers_page::ServerList::Lan && gen == self.steam.generation {
                        let mut changed = false;
                        for mut r in rows {
                            if !self
                                .servers
                                .iter()
                                .any(|existing| existing.ip == r.ip && existing.port == r.port)
                            {
                                r.fav = self.browser.is_fav(&r);
                                r.ensure_index();
                                self.servers.push(r);
                                changed = true;
                            }
                        }
                        if changed {
                            self.browser.bump_rev();
                        }
                    }
                }
                GuiEvent::ServerDetail(ip, port, name, map, players, max, ping) => {
                    if let Ok(addr) = ip.parse::<std::net::Ipv4Addr>() {
                        if max > 0 && port <= u16::MAX as u32 {
                            self.intel.record_sample(
                                (u32::from(addr), port as u16),
                                intel::now_unix_mins(),
                                players.min(u16::MAX as u32) as u16,
                                max.min(u16::MAX as u32) as u16,
                            );
                        }
                    }
                    for s in self.servers.iter_mut() {
                        if s.ip == ip && s.port == port {
                            s.name = Some(name.clone());
                            s.map = map.clone();
                            s.players = Some(players);
                            s.max_players = Some(max);
                            s.ping_ms = Some(ping);
                            s.rebuild_index();
                            self.browser.bump_rev();
                            break;
                        }
                    }
                    if let Some((row, auto_join)) =
                        self.watcher
                            .on_detail(&ip, port, &name, &map, players, max, ping)
                    {
                        self.desktop.alert_slot_open(auto_join);
                        self.push_log(format!(
                            "Slot open on {}: {players}/{max}.",
                            row.display_name().unwrap_or(&row.ip)
                        ));
                        if auto_join && !self.running {
                            self.watcher.stop();
                            self.page = Page::Servers;
                            self.begin_join(row);
                        }
                    }
                }
            }
        }
        if repaint {
            ctx.request_repaint();
        }
    }
}

fn launch_worker(paths: GamePaths, params: Vec<String>, use_be: bool, tx: mpsc::Sender<GuiEvent>) {
    let executor = GameExecutor::new(paths);
    let mut child = match executor.run_game(&params, use_be, BattlEyeLogMode::ReportStatusToOutput)
    {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(GuiEvent::Error(format!("launch failed: {e}")));
            let _ = tx.send(GuiEvent::Exited(None));
            return;
        }
    };
    let _ = tx.send(GuiEvent::Log(format!("spawned pid {}", child.id())));

    if use_be {
        if let Some(stdout) = child.stdout.take() {
            let (bt_tx, bt_rx) = mpsc::channel();
            std::thread::spawn(move || GameExecutor::pump_battl_eye_stdout(stdout, bt_tx));
            let tx2 = tx.clone();
            std::thread::spawn(move || {
                while let Ok(ev) = bt_rx.recv() {
                    let eof = matches!(ev, BeEvent::Eof);
                    let _ = tx2.send(GuiEvent::Be(ev));
                    if eof {
                        break;
                    }
                }
            });
        }
        match executor::wait_for_game_process(Duration::from_secs(60)) {
            Some(pid) => {
                let _ = tx.send(GuiEvent::GameSeen(pid));
                crate::winproc::wait_for_process_exit(pid, crate::locator::GAME_EXE_64);
                let _ = tx.send(GuiEvent::GameGone);
            }
            None => {
                let _ = tx.send(GuiEvent::Error(
                    "Game process not found within 60s. Check Steam and BattlEye.".into(),
                ));
            }
        }
    } else {
        let _ = tx.send(GuiEvent::GameSeen(child.id()));
    }
    let code = child.wait().ok().and_then(|s| s.code());
    if !use_be {
        let _ = tx.send(GuiEvent::GameGone);
    }
    if code != Some(0) {
        let _ = tx.send(GuiEvent::Error(format!(
            "Game or launcher stopped with status {code:?}."
        )));
    }
    let _ = tx.send(GuiEvent::Exited(code));
}

use std::time::Duration;
