//! Launcher shell. The supplied 1248x841 reference shows Mods, with a single
//! center-cropped photo behind the rail, banner and translucent content.
mod art;
mod browser;
mod catalog;
mod desktop;
mod live;
pub fn software_rendering() -> bool {
    pages::Views::new().software
}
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

enum GuiEvent {
    Be(BeEvent),
    Log(String),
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
    NewsFetched(Result<NewsCache, String>),
    ServerDetail(String, u32, String, String, u32, u32, u32), // ip, port, name, map, players, max, ping_ms
}

pub struct LauncherApp {
    #[cfg(debug_assertions)]
    captures: Option<screenshots::Run>,
    ui_context: egui::Context,
    session: session::Session,
    safe_mode: bool,
    capture_mode: bool,
    pending_join: Option<(ServerRow, Option<review::Requirements>)>,
    preparing: Option<crate::preflight::Job>,
    mod_watch: mods_page::FolderWatch,
    steam: steam::Steam,
    desktop: desktop::Desktop,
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

use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke};

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

fn texture(ctx: &egui::Context, name: &'static str, bytes: &[u8]) -> egui::TextureHandle {
    let id = egui::Id::new(("launcher_image", name));
    if let Some(t) = ctx.data_mut(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return t;
    }
    let image = image::load_from_memory(bytes)
        .unwrap_or_else(|_| image::load_from_memory(include_bytes!("../assets/icon.png")).unwrap())
        .to_rgba8();
    let pixels = egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    );
    let tex = ctx.load_texture(name, pixels, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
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

fn scene(ui: &egui::Ui, screen: Rect) {
    let bytes = art::get("bg_1.jpg");
    if bytes.is_empty() {
        ui.painter().rect_filled(screen, 0., PANEL2);
        return;
    }
    let tex = texture(ui.ctx(), "scene", bytes);
    // WPF UniformToFill keeps the scene centered at both aspect ratios.
    let size = tex.size_vec2();
    let scale = (screen.width() / size.x).max(screen.height() / size.y);
    let uv = Rect::from_center_size(pos2(0.5, 0.5), screen.size() / (size * scale));
    ui.painter().image(tex.id(), screen, uv, Color32::WHITE);
}

pub const STRIP_H: f32 = 46.0;
pub const ROW_H: f32 = 42.0;

pub fn apply_theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.faint_bg_color = PANEL2;
    v.extreme_bg_color = BG;
    v.selection.bg_fill = RED.linear_multiply(0.5);
    v.selection.stroke = egui::Stroke::NONE;
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.weak_bg_fill = PANEL;
    v.widgets.hovered.weak_bg_fill = ROW_HOVER;
    v.widgets.active.weak_bg_fill = RED.linear_multiply(0.35);
    v.widgets.inactive.weak_bg_fill = PANEL2;
    v.hyperlink_color = egui::Color32::from_rgb(0xE0, 0x60, 0x5E);
    ctx.set_visuals(v);
}

impl LauncherApp {
    pub fn new(cc: &eframe::CreationContext<'_>, cmd: &crate::params::CommandParameters) -> Self {
        // Use the system face when present, retaining egui's glyph fallbacks.
        let mut fonts = egui::FontDefinitions::default();
        if let Some(bytes) = std::env::var_os("WINDIR").and_then(|dir| {
            std::fs::read(std::path::PathBuf::from(dir).join("Fonts/arial.ttf")).ok()
        }) {
            fonts
                .font_data
                .insert("Arial".into(), egui::FontData::from_owned(bytes));
            fonts
                .families
                .get_mut(&egui::FontFamily::Proportional)
                .unwrap()
                .insert(0, "Arial".into());
        }
        let mut bold = fonts.families[&egui::FontFamily::Proportional].clone();
        if let Some(bytes) = std::env::var_os("WINDIR").and_then(|root| {
            std::fs::read(std::path::PathBuf::from(root).join("Fonts/arialbd.ttf")).ok()
        }) {
            fonts
                .font_data
                .insert("Arial Bold".into(), egui::FontData::from_owned(bytes));
            bold.insert(0, "Arial Bold".into());
        }
        fonts
            .families
            .insert(egui::FontFamily::Name("bold".into()), bold);
        cc.egui_ctx.set_fonts(fonts);
        apply_theme(&cc.egui_ctx);
        // Keep the fixed rails and the server toolbar usable when resizing.
        cc.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::MinInnerSize(vec2(960., 520.)));
        let paths = GamePaths::locate().unwrap_or_else(|_| GamePaths {
            game_dir: std::env::current_dir().unwrap_or_default(),
            game_exe: "DayZ_x64.exe".into(),
            battl_eye_exe: "DayZ_BE.exe".into(),
        });
        art::load(&paths.game_dir);
        let settings = Settings::load(&paths.game_dir);
        let (tx, rx) = mpsc::channel();
        #[cfg(debug_assertions)]
        let captures = screenshots::Run::new();
        #[cfg(debug_assertions)]
        let offline = captures.is_some();
        #[cfg(not(debug_assertions))]
        let offline = false;
        let mut steam = steam::Steam::default();
        if !offline {
            let _ = steam.connect();
        }
        let mut mod_list = mods_page::scan_mods(&paths.game_dir, steam.subscriptions().as_ref());
        let presets = presets::load_presets(&presets::presets_folder());
        // EULA display preferences are independent of anti-cheat selection.
        let use_be = true;
        let params_text = if cmd.non_launcher_parameters.is_empty() {
            settings.last_parameters.clone()
        } else {
            crate::params::join(&cmd.non_launcher_parameters)
        };
        let server_ip = settings.server_ip.clone();
        let server_port = settings.server_port.clone();
        let news_cache = news::load_cache(offline);

        let mut views = if cmd.safe_mode {
            pages::Views::default()
        } else {
            pages::Views::new()
        };
        views.show_log = cmd.dev_mode;
        views.params.set_command(!params_text.is_empty());
        let page = pages::START_PAGES[views.default_page];
        mods_page::scan_watched(&mut mod_list, &views.watched, &paths.game_dir);
        let mut app = Self {
            #[cfg(debug_assertions)]
            captures,
            capture_mode: offline,
            ui_context: cc.egui_ctx.clone(),
            session: session::Session::default(),
            safe_mode: cmd.safe_mode,
            pending_join: None,
            preparing: None,
            mod_watch: Default::default(),
            steam,
            desktop: desktop::Desktop::new(cc),
            review: Default::default(),
            peers: if offline || cmd.safe_mode {
                Default::default()
            } else {
                review::discovery::Peers::restore()
            },
            views,
            status: status::SteamStatus::default(),
            browser: servers_page::Browser::default(),
            game_version: Self::game_version(&paths),
            paths,
            page,
            use_be,
            params_text,
            server_ip,
            server_port,
            direct_open: false,
            servers: Vec::new(),
            tab: servers_page::ServerList::Favorites,
            search: String::new(),
            selected: None,
            preset_open: false,
            mod_search: String::new(),
            local_path: String::new(),
            local_open: false,
            mod_list,
            presets,
            active_preset: None,
            preset_new_name: String::new(),
            news: news_cache,
            news_post: None,
            news_page_idx: 1,
            news_pending: true,
            log: vec!["launcher-rs ready".into()],
            rx,
            tx: tx.clone(),
            running: false,
            game_pid: None,
            be_status: "ready".into(),
        };

        app.update_ownership();
        app.news_pending = !offline;
        if !offline {
            let tx2 = tx.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                let r = news::fetch_news(2);
                let _ = tx2.send(GuiEvent::NewsFetched(r));
                ctx.request_repaint();
            });
        }
        app.active_preset = mods_page::last_preset(&app.presets);
        if !offline && !cmd.safe_mode {
            let state = session::Session::load();
            if let Some(be) = state.be {
                app.use_be = be || cmd.use_battl_eye
            }
            app.views.params.restore(&state.parameters);
            if !state.last_host.is_empty() {
                app.server_ip = state.last_host.clone();
                app.server_port = state.last_port.clone();
            }
            if state.be.is_some() {
                app.active_preset = state.preset.clone();
                mods_page::add_local_paths(&mut app.mod_list, &state.local);
                mods_page::select_ids(&mut app.mod_list, &state.enabled_mods);
            }
            if let Some(favorites) = state.favorites.as_ref() {
                app.browser.favorites = favorites.clone();
                app.browser.loaded = true;
            }
            app.session = state;
        }
        app.preload_servers();
        app.tab.refresh(&mut app);
        if !offline && !cmd.safe_mode && app.session.be.is_none() {
            mods_page::apply_preset(&mut app);
        }
        if !cmd.non_launcher_parameters.is_empty() {
            app.views.params.set_command(true);
        }
        app.push_log(format!("server list: {} entries", app.servers.len()));

        app
    }

    pub fn push_log(&mut self, s: impl Into<String>) {
        self.log.push(s.into());
        if self.log.len() > 500 {
            self.log.drain(..100);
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
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.park_servers();
        self.steam.save_partial_lists();
        self.save_session();
    }
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        for (id, folder) in self.steam.poll(ctx) {
            mods_page::installed(&mut self.mod_list, id, folder);
            self.push_log(format!("Workshop item {id} installed."));
        }
        for error in self.steam.download_errors(self.preparing.as_ref()) {
            self.fail(error);
        }
        if self.page != Page::Servers && self.browser.mods {
            self.browser.mods = false;
            self.review.automatic = false;
            self.review.target = None;
            self.review.row = None;
            self.review.password.clear();
        }
        self.drain_events(ctx);
        self.poll_preflight(ctx);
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
        if self.running {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        let screen = ctx.screen_rect();
        let (w, h) = (screen.width(), screen.height());
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG))
            .show(ctx, |ui| {
                scene(ui, screen);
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
                    job.status()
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
            });
    }
}

impl LauncherApp {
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
        icon(
            ui,
            "logo",
            crate::gui::art::get("dayz_logo.png"),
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
        icon(
            ui,
            "options",
            crate::gui::art::get("options.png"),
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
                    .rect_filled(rect(0., r.top(), 10., 43.), 0., RED);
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
                    RED_HOVER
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
                .rect_filled(r, 0., if hovered { RED_HOVER } else { RED });
        }
        ui.painter().rect_stroke(
            play.shrink(0.5),
            0.,
            Stroke::new(1_f32, Color32::from_rgb(130, 35, 35)),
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
                .filter_map(|m| m.id.map(presets::AddonId::Steam))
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
        ctx.request_repaint_after(Duration::from_millis(30));
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Mod verification worker stopped unexpectedly.".into()),
        };
        self.preparing = None;
        self.running = false;
        match result {
            Ok(ready) if executor::find_game_processes().is_empty() => {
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
        let use_be = self.use_be && !parameters_contains_server(&params);
        tracing::info!(
            "Launch requested: BattlEye={use_be}, arguments={}, server selected={}",
            params.len(),
            params.iter().any(|p| p.starts_with("-connect="))
        );
        self.push_log(format!("Launching game (BE={use_be})"));
        self.save_session();
        self.running = true;
        self.be_status = "starting".into();
        let paths = self.paths.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || launch_worker(paths, params, use_be, tx));
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        let mut repaint = false;
        while let Ok(ev) = self.rx.try_recv() {
            repaint = true;
            match ev {
                GuiEvent::Be(BeEvent::Status(s)) => {
                    self.be_status = format!("{:?}", s);
                    self.push_log(format!("BE: {:?}", s));
                }
                GuiEvent::Be(BeEvent::StatusWithMessage(s, m)) => {
                    self.be_status = format!("{:?}", s);
                    self.push_log(format!("BE {:?}: {}", s, m));
                }
                GuiEvent::Be(BeEvent::GameLaunched) => {
                    self.push_log("BE: launching game".to_string())
                }
                GuiEvent::Be(BeEvent::Eof) => self.push_log("BE: status stream closed".to_string()),
                GuiEvent::Requirements(g, row, result) => {
                    if g == self.review.generation
                        && self.review.target.is_some()
                        && self.browser.mods
                        && self.page == Page::Servers
                    {
                        self.review.row = Some(*row);
                        if let Err(e) = &result {
                            self.push_log(format!("Server requirements: {e}"))
                        }
                        self.review.pending_subscriptions = result
                            .as_ref()
                            .map(|req| self.subscription_ids(req))
                            .unwrap_or_default();
                        self.review.result = Some(result);
                        self.review.confirm = false;
                    }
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
                GuiEvent::ServerDetail(ip, port, name, map, players, max, ping) => {
                    for s in self.servers.iter_mut() {
                        if s.ip == ip && s.port == port {
                            s.name = Some(name);
                            s.map = map;
                            s.players = Some(players);
                            s.max_players = Some(max);
                            s.ping_ms = Some(ping);
                            break;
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
                loop {
                    std::thread::sleep(Duration::from_secs(5));
                    if executor::find_game_processes().is_empty() {
                        break;
                    }
                }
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
