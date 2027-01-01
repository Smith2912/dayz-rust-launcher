//! Debug-only native framebuffer sweep. No fixture images or replacement view data.
use super::*;
use servers_page::ServerList;
use std::path::PathBuf;
const CASES: &[&str] = &[
    "news-list",
    "article",
    "news-end",
    "news-detail",
    "parameters",
    "parameters-all",
    "parameters-client",
    "mods",
    "mod-detail",
    "mod-actions",
    "mod-graph",
    "mods-menu",
    "presets",
    "preset-save-as",
    "battleye",
    "dlc",
    "servers",
    "server-detail",
    "server-mods",
    "server-more",
    "direct",
    "recent",
    "friends",
    "official",
    "filters",
    "sort-menu",
    "community",
    "lan",
    "options-menu",
    "options",
    "options-bottom",
    "options-mods",
    "config-modal",
    "local-server",
    "servers-compact",
    "play-menu",
    "news",
    "news-top",
    "news-closed",
    "article-close",
    "parameters-end",
    "mods-list",
    "mod-expanded",
    "server-selected",
    "direct-dismiss",
    "direct-cancel",
    "sort",
];
pub(super) struct Run {
    dir: PathBuf,
    index: usize,
    frame: u32,
}
impl Run {
    pub fn new() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("DAYZ_UI_CAPTURE")?);
        std::fs::create_dir_all(&dir).ok()?;
        Some(Self {
            dir,
            index: 0,
            frame: 0,
        })
    }
    /// Replay hover positions measured at the center of the reference cursor glow. This supplies
    /// egui pointer events only; it never moves the Windows cursor or clicks.
    pub fn pointer(&self, input: &mut egui::RawInput) {
        if std::env::var_os("DAYZ_UI_HOVER").is_none() {
            return;
        }
        let point = match CASES.get(self.index).copied() {
            Some("article-close") => pos2(470., 182.),
            Some("article") => pos2(474., 188.),
            Some("battleye") => pos2(80., 288.),
            Some("community") => pos2(804., 94.),
            Some("direct-cancel") => pos2(774., 490.),
            Some("direct-dismiss") => pos2(1156., 764.),
            Some("direct") => pos2(1156., 764.),
            Some("dlc") => pos2(70., 322.),
            Some("filters") => pos2(1014., 136.),
            Some("friends") => pos2(556., 96.),
            Some("lan") => pos2(926., 96.),
            Some("mod-actions") => pos2(1154., 542.),
            Some("mod-detail") => pos2(1230., 334.),
            Some("mod-expanded") => pos2(1154., 542.),
            Some("mods-list") => pos2(1230., 334.),
            Some("mods-menu") => pos2(554., 140.),
            Some("mods") => pos2(82., 244.),
            Some("news-closed") => pos2(442., 378.),
            Some("news-detail") => pos2(480., 204.),
            Some("news-end") => pos2(1242., 766.),
            Some("news-list") => pos2(82., 148.),
            Some("news-top") => pos2(1240., 180.),
            Some("news") => pos2(622., 392.),
            Some("official") => pos2(662., 106.),
            Some("options-menu") => pos2(1076., 16.),
            Some("options-mods") => pos2(526., 98.),
            Some("options") => pos2(1130., 50.),
            Some("parameters-all") => pos2(440., 94.),
            Some("parameters-client") => pos2(1240., 722.),
            Some("parameters-end") => pos2(900., 570.),
            Some("parameters") => pos2(98., 204.),
            Some("play-menu") => pos2(220., 800.),
            Some("preset-save-as") => pos2(1090., 186.),
            Some("presets") => pos2(1236., 96.),
            Some("recent") => pos2(426., 106.),
            Some("server-detail") => pos2(1226., 212.),
            Some("server-mods") => pos2(618., 274.),
            Some("server-more") => pos2(1068., 112.),
            Some("server-selected") => pos2(1050., 792.),
            Some("servers") => pos2(88., 364.),
            Some("sort-menu") => pos2(1226., 176.),
            Some("sort") => pos2(1230., 174.),
            _ => {
                input.events.push(egui::Event::PointerGone);
                return;
            }
        };
        input.events.push(egui::Event::PointerMoved(point));
    }
    pub fn tick(&mut self, ctx: &egui::Context, app: &mut LauncherApp) {
        ctx.request_repaint();
        let Some(&name) = CASES.get(self.index) else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        if self.frame == 0 {
            if self.index == 0 && std::env::var_os("DAYZ_UI_WIDE").is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(2000., 721.)));
            }
            app.page = match name {
                "news-list" | "article" | "news-end" | "news-detail" | "news" | "article-close"
                | "news-top" | "news-closed" => Page::News,
                "parameters" | "parameters-all" | "parameters-client" | "parameters-end" => {
                    Page::Parameters
                }
                "battleye" => Page::BattlEye,
                "dlc" => Page::Dlc,
                "options" | "options-bottom" | "options-mods" | "config-modal" | "local-server"
                | "play-menu" => Page::Options,
                "mods" | "mod-detail" | "mod-actions" | "mod-graph" | "mods-menu" | "mods-list"
                | "mod-expanded" | "presets" | "preset-save-as" => Page::Mods,
                _ => Page::Servers,
            };
            app.views.params.all = matches!(
                name,
                "parameters-all" | "parameters-client" | "parameters-end"
            );
            app.news_post = app
                .news
                .as_ref()
                .and_then(|n| {
                    n.posts.get(match name {
                        "news-detail" | "news-top" => 3,
                        "news-closed" | "article-close" => 2,
                        _ => 0,
                    })
                })
                .filter(|_| {
                    matches!(
                        name,
                        "article" | "news-detail" | "news-top" | "news-closed" | "article-close"
                    )
                })
                .cloned();
            app.views.mods_options = matches!(name, "options-mods" | "play-menu");
            app.views.compact_servers = name == "servers-compact";
            let demo_theme = if name == "servers-compact" {
                pages::AccentTheme::FrostlineCyan
            } else {
                pages::AccentTheme::DayzRed
            };
            app.views.accent_theme = demo_theme;
            set_accent(ctx, demo_theme);
            if name == "config-modal" {
                app.config_modal_open = true;
                app.config_modal_tab = 0;
                app.config_loaded_info = None;
                app.config_notice = None;
                app.config_visual = crate::dayz_config::VisualConfig::default();
            } else {
                app.config_modal_open = false;
            }
            if name == "local-server" {
                app.local_server_open = true;
                app.local_server_dir = crate::locator::locate_server_dir(&app.paths.game_dir);
                app.local_server_missions = app
                    .local_server_dir
                    .as_deref()
                    .map(crate::local_server::discover_missions)
                    .unwrap_or_default();
                app.local_server_notice = None;
                app.local_server_state = LocalServerState::Idle;
            } else {
                app.local_server_open = false;
            }
            if name == "mod-graph" {
                app.mod_graph_open = true;
                app.mod_graph_scanning = false;
                app.mod_graph_conflict_menu = None;
                app.mod_graph_resolve_menu = false;
                app.mod_graph_undo = None;
                app.mod_graph_report = crate::mod_graph::ModGraphReport {
                    issues: vec![
                        crate::mod_graph::ModIssue::PrefixCollision {
                            prefixes: vec!["wastelandnovehicledamagecomplete".into()],
                            mods: vec![
                                (0, "WastelandModsTest".into()),
                                (1, "No Vehicle Damage Complete".into()),
                            ],
                        },
                        crate::mod_graph::ModIssue::LoadOrder {
                            mod_idx: 2,
                            mod_name: "RaG_BaseItems".into(),
                            addon: "rag_core".into(),
                            dep_idx: 3,
                            dep_name: "RaG_Core".into(),
                        },
                        crate::mod_graph::ModIssue::MissingDependency {
                            mod_idx: 4,
                            mod_name: "ExampleAddon".into(),
                            addon: "cf_scripts".into(),
                            provider: Some((5, "CF".into())),
                        },
                    ],
                    mod_warnings: Default::default(),
                    dep_edges: Vec::new(),
                    dep_reqs: Vec::new(),
                    scanned_mods: 91,
                    scanned_pbos: 614,
                };
                app.mod_graph_notice = Some((
                    "Fixed all 8 load-order issue(s). 1 duplicate conflict(s) remain — use Resolve Conflicts.".into(),
                    true,
                ));
            } else {
                app.mod_graph_open = false;
                app.mod_graph_conflict_menu = None;
                app.mod_graph_resolve_menu = false;
            }
            app.views.options_menu = name == "options-menu";
            app.views.play_menu = name == "play-menu";
            app.preset_open = matches!(name, "presets" | "preset-save-as");
            app.views.save_as = name == "preset-save-as";
            app.views.more = name == "mods-menu";
            if let Some(m) = app.mod_list.first_mut() {
                m.expanded = matches!(name, "mod-detail" | "mod-actions" | "mod-expanded");
                app.views.mod_actions = (name == "mod-actions").then(|| m.path.clone());
            }
            if app.page == Page::Servers {
                let tab = match name {
                    "recent" => ServerList::Recent,
                    "friends" => ServerList::Friends,
                    "official" | "filters" | "sort-menu" | "sort" | "servers-compact" => {
                        ServerList::Official
                    }
                    "community" => ServerList::Community,
                    "lan" | "options-menu" => ServerList::Lan,
                    _ => ServerList::Favorites,
                };
                tab.refresh(app);
                if matches!(
                    name,
                    "server-detail"
                        | "server-mods"
                        | "server-more"
                        | "direct"
                        | "server-selected"
                        | "direct-dismiss"
                        | "direct-cancel"
                ) && !app.servers.is_empty()
                {
                    app.selected = Some(0);
                }
                app.browser.mods = matches!(name, "server-mods" | "server-more");
                app.browser.more = name == "server-more";
                // Opt-in, read-only capture of real server requirements. Only
                // query a named catalog row. Never invoke any join actions.
                if app.browser.mods {
                    if let Ok(title) = std::env::var("DAYZ_UI_CAPTURE_SERVER") {
                        let row = ServerList::Community
                            .cached_servers()
                            .into_iter()
                            .find(|r| r.name.as_deref() == Some(&title))
                            .expect("Unknown capture server");
                        let result =
                            review::fetch(&row, None).expect("Server requirements unavailable");
                        app.servers = vec![row];
                        app.selected = Some(0);
                        app.review.result = Some(Ok(result));
                        if name == "server-more"
                            && std::env::var_os("DAYZ_UI_CAPTURE_DISCOVERY").is_some()
                        {
                            app.review.discovery =
                                Some(review::discovery::Editor::open(&app.servers[0]));
                        }
                        if name == "server-more"
                            && std::env::var_os("DAYZ_UI_CAPTURE_MANIFEST").is_some()
                        {
                            app.review.editing_source = Some(String::new());
                        }
                    }
                }
                app.direct_open = matches!(name, "direct" | "direct-dismiss");
                app.browser.focus_ip = app.direct_open;
                app.browser.filter = name == "filters";
                app.browser.focus_filter = app.browser.filter;
                app.browser.sort = name == "sort-menu";
            }
        }
        self.frame += 1;
        if self.frame == 6 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| {
                if let egui::Event::Screenshot { image, .. } = e {
                    Some(image.clone())
                } else {
                    None
                }
            })
        });
        if let Some(im) = image {
            let rgb: Vec<_> = im
                .pixels
                .iter()
                .flat_map(|c| [c.r(), c.g(), c.b()])
                .collect();
            image::save_buffer(
                self.dir.join(format!("{name}.png")),
                &rgb,
                im.width() as u32,
                im.height() as u32,
                image::ColorType::Rgb8,
            )
            .expect("write UI screenshot");
            self.index += 1;
            self.frame = 0;
        }
    }
}
pub(super) fn scroll(area: egui::ScrollArea, run: Option<&Run>) -> egui::ScrollArea {
    match run.and_then(|r| CASES.get(r.index)).copied() {
        Some("news-end" | "news-detail") => area.vertical_scroll_offset(231.),
        Some("parameters-client") => area.vertical_scroll_offset(215.),
        Some("parameters-end") => area.vertical_scroll_offset(48.),
        Some("options-bottom") => area.vertical_scroll_offset(500.),
        Some("news" | "news-top" | "news-closed" | "article-close") => {
            area.vertical_scroll_offset(0.)
        }
        _ => area,
    }
}
