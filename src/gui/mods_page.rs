//! Mods page: port of views/mods/addonmanagement — mod list with WS/Local
//! sources, preset row (PresetLineControl), toolbar.

use super::typography::DisplayText;
use super::{chevron, icon, rect, widgets::*};
use eframe::egui;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke};
use std::path::{Path, PathBuf};

use crate::gui::{LauncherApp, MUTED, RED, RED_HOVER, ROW_HOVER, TEXT};
use crate::presets::{self, AddonId, PresetInfo};

#[derive(Clone)]
pub struct ModEntry {
    pub display: String,
    pub path: String,
    pub enabled: bool,
    pub steam_id: Option<u64>,
    aliases: Vec<String>,
    pub(super) expanded: bool,
    meta: serde_json::Value,
    signatures_present: bool,
}

/// Report paired signature files separately from trust or server acceptance.
/// The launcher does not verify keys during the local mod list scan.
fn has_signatures(dir: &Path) -> bool {
    let Ok(files) = std::fs::read_dir(dir.join("addons")) else {
        return false;
    };
    let mut pbos = Vec::new();
    let mut signed = std::collections::HashSet::new();
    for file in files.flatten() {
        let name = file.file_name().to_string_lossy().to_lowercase();
        if name.ends_with(".pbo") {
            pbos.push(name);
        } else if name.ends_with(".bisign") {
            if let Some((base, _)) = name.split_once(".pbo.") {
                signed.insert(format!("{base}.pbo"));
            }
        }
    }
    !pbos.is_empty() && pbos.iter().all(|p| signed.contains(p))
}
fn entry(path: String, display: String, steam_id: Option<u64>) -> ModEntry {
    ModEntry {
        path,
        display,
        steam_id,
        enabled: false,
        aliases: Vec::new(),
        expanded: false,
        meta: serde_json::Value::Null,
        signatures_present: false,
    }
}

/// Both launcher folders can contain junctions to the same Workshop item.
/// Keep the first path (the preset resolver prefers !dzbl) and accept either alias.
pub fn scan_mods(
    game_dir: &Path,
    subscriptions: Option<&std::collections::HashSet<u64>>,
) -> Vec<ModEntry> {
    let mut out = scan_mods_fast(game_dir, subscriptions);
    for m in &mut out {
        m.signatures_present = has_signatures(&game_dir.join(&m.path));
    }
    out
}

/// Fast startup mod scan that skips per-mod `addons/` directory reads so the
/// Mods list populates immediately. Signatures fill in on a background thread.
pub fn scan_mods_fast(
    game_dir: &Path,
    subscriptions: Option<&std::collections::HashSet<u64>>,
) -> Vec<ModEntry> {
    let mut out: Vec<ModEntry> = Vec::new();
    let mut seen = std::collections::HashMap::<PathBuf, usize>::new();
    for root in ["!dzbl", "!Workshop"] {
        let Ok(entries) = std::fs::read_dir(game_dir.join(root)) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(label) = name.strip_prefix('@') else {
                continue;
            };
            if !e.path().is_dir() {
                continue;
            }
            let path = format!("{root}\\{name}");
            let target = e.path().canonicalize().unwrap_or_else(|_| e.path());
            if let Some(&idx) = seen.get(&target) {
                out[idx].aliases.push(path);
                continue;
            }
            let (display, id) = split_name(label);
            seen.insert(target, out.len());
            out.push(entry(path, display.into(), id));
        }
    }

    if let Some(ids) = subscriptions {
        scan_workshop(game_dir, &mut out, &mut seen, ids);
    }
    // A directory can remain linked after a Workshop subscription ends. Keep
    // unmatched links as fallbacks, and merge the launcher's local folders.
    let steam = json("Steam.json");
    if let Some(extensions) = steam["Extensions"].as_array() {
        let mut metadata = std::collections::HashMap::new();
        for ext in extensions {
            if let Some(name) = ext["DisplayName"].as_str() {
                metadata.entry(name.to_ascii_lowercase()).or_insert(ext);
            }
        }
        for m in &mut out {
            if let Some(&ext) = metadata.get(&m.display.to_ascii_lowercase()) {
                m.meta = ext.clone();
                if let Some(id) = ext["Id"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("steam:"))
                    .and_then(|s| s.parse().ok())
                {
                    m.steam_id.get_or_insert(id);
                }
            }
        }
    }
    if let Some(local) = json("Local.json")["userDirectories"].as_array() {
        for path in local.iter().filter_map(|v| v.as_str()) {
            let dir = Path::new(path);
            if !dir.is_dir() {
                continue;
            }
            let target = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
            if let Some(i) = seen.get(&target) {
                out[*i].aliases.push(path.into());
                continue;
            }
            let name = dir
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .trim_start_matches('@')
                .to_owned();
            if let Some(m) = out
                .iter_mut()
                .find(|m| m.display.eq_ignore_ascii_case(&name) && m.meta.is_null())
            {
                m.aliases.push(m.path.clone());
                m.path = path.into();
                m.steam_id = None;
                continue;
            }
            seen.insert(target, out.len());
            out.push(entry(path.into(), name, None));
        }
    }
    out.sort_by_cached_key(|m| m.display.to_lowercase());
    out
}

pub fn check_signatures_batch(game_dir: &Path, paths: Vec<String>) -> Vec<(String, bool)> {
    paths
        .into_iter()
        .map(|p| {
            let ok = has_signatures(&game_dir.join(&p));
            (p, ok)
        })
        .collect()
}

pub fn apply_signatures(mods: &mut [ModEntry], results: Vec<(String, bool)>) {
    let map: rustc_hash::FxHashMap<String, bool> = results
        .into_iter()
        .map(|(p, ok)| (p.to_ascii_lowercase(), ok))
        .collect();
    for m in mods {
        if let Some(&ok) = map.get(&m.path.to_ascii_lowercase()) {
            m.signatures_present = ok;
        }
    }
}

fn workshop_root(game: &Path) -> Option<PathBuf> {
    Some(game.parent()?.parent()?.join("workshop/content/221100"))
}

fn scan_workshop(
    game: &Path,
    mods: &mut Vec<ModEntry>,
    seen: &mut std::collections::HashMap<PathBuf, usize>,
    subscriptions: &std::collections::HashSet<u64>,
) {
    let Some(root) = workshop_root(game) else {
        return;
    };
    let Ok(dirs) = std::fs::read_dir(root) else {
        return;
    };
    let mut known: std::collections::HashSet<_> = mods.iter().filter_map(|m| m.steam_id).collect();
    for item in dirs.flatten() {
        let Ok(id) = item.file_name().to_string_lossy().parse::<u64>() else {
            continue;
        };
        let folder = item.path();
        if id == 0 || !subscriptions.contains(&id) || !folder.join("addons").is_dir() {
            continue;
        }
        let Ok(real) = folder.canonicalize() else {
            continue;
        };
        if let Some(&idx) = seen.get(&real) {
            mods[idx].steam_id = Some(id);
            mods[idx].aliases.push(folder.display().to_string());
        } else if known.insert(id) {
            seen.insert(real, mods.len());
            mods.push(workshop_entry(id, folder.display().to_string()));
        }
    }
}

#[derive(Default)]
pub(super) struct FolderWatch {
    last: Option<std::time::Instant>,
    stamps: Vec<(PathBuf, Option<std::time::SystemTime>)>,
}
impl FolderWatch {
    pub fn changed(&mut self, ctx: &egui::Context, dirs: &[String], game: &Path) -> bool {
        let delay = std::time::Duration::from_secs(4);
        ctx.request_repaint_after(delay);
        if self.last.is_some_and(|t| t.elapsed() < delay) {
            return false;
        }
        let stamps = dirs
            .iter()
            .map(PathBuf::from)
            .chain(workshop_root(game))
            .chain([game.join("!Workshop"), game.join("!dzbl")])
            .map(|p| {
                let t = p.metadata().and_then(|m| m.modified()).ok();
                (p, t)
            })
            .collect::<Vec<_>>();
        let changed = self.last.is_some() && stamps != self.stamps;
        self.stamps = stamps;
        self.last = Some(std::time::Instant::now());
        changed
    }
}

pub(super) fn scan_watched(mods: &mut Vec<ModEntry>, folders: &[String], game_dir: &Path) {
    let mut known: std::collections::HashSet<_> = mods
        .iter()
        .filter_map(|m| game_dir.join(&m.path).canonicalize().ok())
        .collect();
    for folder in folders {
        if !Path::new(folder).is_absolute() {
            continue;
        }
        let Ok(dirs) = std::fs::read_dir(folder) else {
            continue;
        };
        for e in dirs.flatten() {
            let dir = e.path();
            if !dir.join("Addons").is_dir() || dir.to_string_lossy().contains([';', '"']) {
                continue;
            }
            let Ok(path) = dir.canonicalize() else {
                continue;
            };
            if !known.insert(path) {
                continue;
            }
            let label = e
                .file_name()
                .to_string_lossy()
                .trim_start_matches('@')
                .to_string();
            let mut watched = entry(dir.display().to_string(), label, None);
            watched.signatures_present = has_signatures(&dir);
            mods.push(watched);
        }
    }
    mods.sort_by_cached_key(|m| m.display.to_lowercase());
}
pub(super) fn refresh(app: &mut LauncherApp) {
    let mut found = scan_mods(&app.paths.game_dir, app.steam.subscriptions().as_ref());
    scan_watched(&mut found, &app.views.watched, &app.paths.game_dir);
    add_local_paths(&mut found, &app.session.local);
    let expanded: std::collections::HashSet<_> = app
        .mod_list
        .iter()
        .filter(|m| m.expanded)
        .map(|m| m.path.to_ascii_lowercase())
        .collect();
    for m in &mut found {
        m.expanded = expanded.contains(&m.path.to_ascii_lowercase());
    }
    select_ids(&mut found, &current_ids(app));
    app.mod_list = found;
}

fn split_name(label: &str) -> (&str, Option<u64>) {
    if let Some((name, suffix)) = label.rsplit_once('_') {
        if let Ok(id) = suffix.parse() {
            return (name, Some(id));
        }
    }
    (label, None)
}

fn matches_path(m: &ModEntry, path: &str) -> bool {
    m.path.eq_ignore_ascii_case(path) || m.aliases.iter().any(|a| a.eq_ignore_ascii_case(path))
}

pub(super) fn last_preset(presets: &[PresetInfo]) -> Option<String> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Bohemia_Interactive_a.s");
    let folder = std::fs::read_dir(base).ok()?.flatten().find(|e| {
        e.file_name()
            .to_string_lossy()
            .starts_with("DayZLauncher.exe_")
    })?;
    let path = std::fs::read_dir(folder.path())
        .ok()?
        .flatten()
        .map(|e| e.path().join("user.config"))
        .filter(|p| p.is_file())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())?;
    let config = std::fs::read_to_string(path).ok()?;
    let name = config
        .split_once("name=\"LastActivePreset\"")?
        .1
        .split_once("<value>")?
        .1
        .split_once("</value>")?
        .0;
    presets
        .iter()
        .find(|p| p.name == name)
        .map(|p| p.name.clone())
}
pub(super) fn preset_menu(ui: &mut egui::Ui, app: &mut LauncherApp, w: f32) {
    let r = rect(w - 192., 80., 192., 38.);
    let resp = ui.interact(r, ui.id().with("preset"), Sense::click());
    let p = ui.painter();
    p.rect_filled(
        r,
        0.,
        Color32::from_black_alpha(if resp.hovered() { 155 } else { 100 }),
    );
    p.display_text(
        pos2(r.left() + 10., 98.),
        Align2::LEFT_CENTER,
        "PRESET",
        FontId::proportional(14.),
        TEXT,
    );
    let name = app.active_preset.as_deref().unwrap_or("Default");
    p.with_clip_rect(r.shrink2(vec2(43., 0.))).display_text(
        pos2(r.left() + 74., 98.),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(14.),
        Color32::WHITE,
    );
    chevron(ui, pos2(w - 16., 99.), app.preset_open, TEXT);
    let modified = app
        .active_preset
        .as_ref()
        .and_then(|n| app.presets.iter().find(|pi| &pi.name == n))
        .map_or_else(
            || app.mod_list.iter().any(|m| m.enabled),
            |pi| pi.ids != current_ids(app),
        );
    if modified {
        p.display_text(
            pos2(w - 38., 98.),
            Align2::CENTER_CENTER,
            "*",
            FontId::proportional(23.),
            RED_HOVER,
        );
    }
    if resp.on_hover_text(name).clicked() {
        app.preset_open = !app.preset_open;
    }

    if !app.preset_open {
        return;
    }
    let bounds = rect(w - 336., 119., 336., ui.ctx().screen_rect().height() - 165.);
    if !app.views.import_open && dismissed(ui, bounds.union(r)) {
        app.preset_open = false;
        app.views.save_as = false;
        return;
    }
    egui::Area::new(egui::Id::new("preset_drawer"))
        .order(egui::Order::Foreground)
        .movable(false)
        .fixed_pos(bounds.min)
        .show(ui.ctx(), |ui| {
            let (area, _) = ui.allocate_exact_size(bounds.size(), Sense::click());
            ui.painter().rect_filled(area, 0., BLACK);
            border(ui, area, LINE);
            let x = area.left() + 10.;
            if button(ui, rect(x, 128., 315., 36.), "SAVE", false) {
                save_active_or_new(app, app.active_preset.clone());
            }
            if app.views.save_as {
                let valid = !app.preset_new_name.trim().is_empty()
                    && app
                        .preset_new_name
                        .chars()
                        .all(|c| c.is_alphanumeric() || " -_".contains(c));
                let field = rect(x, 169., 272., 34.);
                input(ui, field, &mut app.preset_new_name, "", "preset-name");
                if !valid {
                    border(ui, field, RED);
                }
                if button(ui, rect(x + 272., 169., 22., 34.), "✓", false) && valid {
                    let name = app.preset_new_name.trim().to_string();
                    if let Some(old) = app.views.rename_from.take() {
                        match presets::rename_preset(&presets::presets_folder(), &old, &name) {
                            Ok(()) => {
                                if app.active_preset.as_ref() == Some(&old) {
                                    app.active_preset = Some(name);
                                }
                                app.presets = presets::load_presets(&presets::presets_folder());
                                app.save_session();
                            }
                            Err(e) => app.fail(format!("Could not rename preset: {e}")),
                        }
                    } else if app
                        .presets
                        .iter()
                        .any(|p| p.name.eq_ignore_ascii_case(&name))
                    {
                        app.fail(
                            "A preset with that name already exists. Choose a different name.",
                        );
                    } else {
                        save_active_or_new(app, Some(name));
                    }
                    app.preset_new_name.clear();
                    app.views.save_as = false;
                }
                if button(ui, rect(x + 294., 169., 21., 34.), "✕", false) {
                    app.views.save_as = false;
                }
                if !valid {
                    ui.painter().rect_filled(
                        rect(x, 203., 301., 48.),
                        0.,
                        Color32::from_rgb(116, 0, 0),
                    );
                    text(ui, x + 5., 215., "Enter a valid preset name.", 14., WHITE);
                }
            } else if button(ui, rect(x, 168., 315., 36.), "SAVE AS...", false) {
                app.views.rename_from = None;
                app.preset_new_name.clear();
                app.views.save_as = true;
            }
            let mut chosen = None;
            for (i, pi) in app.presets.iter().enumerate() {
                let y = if app.views.save_as { 274. } else { 230. } + 44. * i as f32;
                let pick = hit(ui, rect(x, y - 20., 240., 40.), ("select", i));
                if pick.hovered() {
                    ui.painter().rect_filled(pick.rect, 0., LINE);
                }
                text(ui, x + 6., y, &pi.name, 14., WHITE);
                if pick.on_hover_text(&pi.last_update).clicked() {
                    chosen = Some(pi.name.clone());
                }
                if button(ui, rect(x + 243., y - 13., 25., 26.), "↻", false) {
                    chosen = Some(pi.name.clone());
                }
                if button(ui, rect(x + 270., y - 13., 25., 26.), "✎", false) {
                    app.views.rename_from = Some(pi.name.clone());
                    app.preset_new_name = pi.name.clone();
                    app.views.save_as = true;
                }
                if button(ui, rect(x + 297., y - 13., 20., 26.), "×", false) {
                    app.views.delete_preset = Some(pi.name.clone());
                }
            }
            if let Some(n) = chosen {
                app.active_preset = Some(n);
                apply_preset(app);
                app.preset_open = false;
            }
            if let Some(name) = app.views.delete_preset.clone() {
                let y = area.bottom() - 155.;
                text(ui, x, y, format!("Delete {name}?"), 14., WHITE);
                if button(ui, rect(x, y + 18., 100., 29.), "Delete", true) {
                    if let Some(pi) = app.presets.iter().find(|pi| pi.name == name) {
                        if presets::remove_preset(&presets::presets_folder(), pi).is_ok() {
                            app.presets = presets::load_presets(&presets::presets_folder());
                            if app.active_preset.as_ref() == Some(&name) {
                                app.active_preset = None;
                            }
                        }
                    }
                    app.views.delete_preset = None;
                }
                if button(ui, rect(x + 110., y + 18., 90., 29.), "Cancel", false) {
                    app.views.delete_preset = None;
                }
            }
            if button(ui, rect(x, area.bottom() - 53., 315., 36.), "Import", false) {
                app.views.import_open = true;
            }
        });
    import_dialog(ui, app);
}
fn import_dialog(ui: &egui::Ui, app: &mut LauncherApp) {
    let mut open = app.views.import_open;
    egui::Window::new("Import preset")
        .open(&mut open)
        .show(ui.ctx(), |ui| {
            ui.label("DayZ preset or text file of Workshop IDs");
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut app.views.import_path);
                if ui.button("Browse…").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("DayZ mod list", &["preset2", "defaultpreset2", "txt"])
                        .pick_file()
                    {
                        app.views.import_path = p.display().to_string();
                    }
                }
            });
            if ui.button("Load selection").clicked() {
                match presets::import_ids(Path::new(app.views.import_path.trim())) {
                    Ok(ids) => {
                        let missing = select_ids(&mut app.mod_list, &ids);
                        app.active_preset = None;
                        app.views.import_open = false;
                        app.preset_open = false;
                        if !missing.is_empty() {
                            app.push_log(format!(
                                "{} unresolved items kept for preflight.",
                                missing.len()
                            ));
                        }
                        app.save_session();
                    }
                    Err(e) => app.fail(format!("Import failed: {e}")),
                }
            }
        });
    app.views.import_open &= open;
}
pub(super) fn local_dialog(ui: &mut egui::Ui, app: &mut LauncherApp) {
    let mut open = app.local_open;
    let mut added = false;
    let watching = app.page == super::Page::Options;
    egui::Window::new(if watching {
        "Watched folder"
    } else {
        "Local mod"
    })
    .open(&mut open)
    .resizable(false)
    .show(ui.ctx(), |ui| {
        ui.label(if watching {
            "Path to a directory containing mod folders"
        } else {
            "Path to a local mod folder"
        });
        ui.add(egui::TextEdit::singleline(&mut app.local_path).desired_width(430.));
        if ui.button("Browse…").clicked() {
            if let Some(p) = app.views.pick_folder("Select folder") {
                app.local_path = p.display().to_string();
            }
        }
        let path = Path::new(app.local_path.trim());
        let valid = path.is_absolute()
            && path.is_dir()
            && (watching || path.join("addons").is_dir())
            && !app.local_path.contains([';', '"']);
        if ui
            .add_enabled(
                valid,
                egui::Button::new(if watching { "Add folder" } else { "Add mod" }),
            )
            .clicked()
        {
            if watching {
                let path = path.display().to_string();
                if !app.views.watched.contains(&path) {
                    app.views.watched.push(path);
                    if !app.safe_mode && !app.offline() {
                        app.views.save();
                    }
                    refresh(app);
                }
            } else if !app
                .mod_list
                .iter()
                .any(|m| matches_path(m, app.local_path.trim()))
            {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .trim_start_matches('@')
                    .to_owned();
                app.session.local.push(app.local_path.trim().to_owned());
                let mut local = entry(app.local_path.trim().to_owned(), name, None);
                local.signatures_present = has_signatures(path);
                app.mod_list.push(local);
                app.save_session();
            }
            app.local_path.clear();
            added = true;
        }
    });
    app.local_open = open && !added;
}

fn toolbar(ui: &mut egui::Ui, app: &mut LauncherApp) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 41.), Sense::hover());
    let x = r.left();
    let y = r.top();
    let p = ui.painter().clone();
    p.rect_filled(r, 0., Color32::from_black_alpha(187));
    p.rect_filled(
        rect(x, r.bottom() - 1., r.width(), 1.),
        0.,
        Color32::from_rgba_premultiplied(40, 40, 40, 64),
    );
    for (idx, (offset, width, label, asset)) in [
        (
            0.,
            159.,
            "Steam Workshop",
            crate::gui::art::get("toolbar_button_addsteammod.png"),
        ),
        (
            164.,
            108.,
            "Local mod",
            crate::gui::art::get("toolbar_button_addlocalmod.png"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let button = rect(x + offset, y + 1., width, 38.);
        let resp = ui.interact(button, ui.id().with(label), Sense::click());
        if resp.hovered() {
            p.rect_filled(button, 0., ROW_HOVER);
        }
        let color = if idx == 0 && !resp.hovered() {
            Color32::from_gray(64)
        } else {
            Color32::WHITE
        };
        icon(
            ui,
            label,
            asset,
            rect(
                button.left() + if idx == 0 { 6. } else { 3. },
                y + 6.,
                28.,
                28.,
            ),
            color,
        );
        p.display_text(
            pos2(button.left() + if idx == 0 { 39. } else { 36. }, y + 20.),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(14.),
            color,
        );
        if resp.clicked() {
            if idx == 0 {
                super::pages::steam_link(
                    ui,
                    app,
                    "https://steamcommunity.com/app/221100/workshop/",
                );
            } else {
                app.local_open = true;
            }
        }
    }

    let more = rect(x + 278., y, 80., 40.);
    text(ui, x + 281., y + 19., "••• More", 14., WHITE);
    if hit(ui, more, "more").clicked() {
        app.views.more = !app.views.more;
    }
    if app.views.more {
        let area = rect(x + 278., y + 40., 275., 158.);
        if let Some(idx) = menu_enabled(
            ui,
            "mods-menu",
            area,
            &[
                "Unsubscribe all Steam Workshop mods",
                "Export list of mods to a file...",
                "Import list of mods from a file...",
                "Add watched folder...",
            ],
            &[],
        ) {
            match idx {
                0 => match app.steam.connect() {
                    Ok(c) => {
                        app.views.unsubscribe = c
                            .ugc()
                            .subscribed_items(false)
                            .into_iter()
                            .map(|id| id.0)
                            .collect();
                        if app.views.unsubscribe.is_empty() {
                            app.fail("No subscribed Workshop items.");
                        }
                    }
                    Err(e) => app.fail(e),
                },
                1 => {
                    if let Some(p) = rfd::FileDialog::new()
                        .set_file_name("DayZ selection.preset2")
                        .add_filter("DayZ preset", &["preset2"])
                        .save_file()
                    {
                        let pi = PresetInfo {
                            name: "Export".into(),
                            last_update: String::new(),
                            ids: current_ids(app),
                        };
                        if let Err(e) = std::fs::write(p, presets::create_document(&pi)) {
                            app.fail(format!("Could not export preset: {e}"));
                        }
                    }
                }
                2 => {
                    app.preset_open = true;
                    app.views.import_open = true;
                }
                _ => {
                    app.page = super::Page::Options;
                    app.views.mods_options = true;
                    app.local_open = true;
                }
            }
            app.views.more = false;
        }
        if dismissed(ui, area.union(more)) {
            app.views.more = false;
        }
    }
    chevron(ui, pos2(x + 345., y + 19.), false, TEXT);
    let search = rect(r.right() - 297., y + 4., 294., 32.);
    p.rect_filled(search, 0., Color32::BLACK);
    p.rect_stroke(
        search.shrink(0.5),
        0.,
        Stroke::new(1_f32, Color32::from_gray(52)),
    );
    icon(
        ui,
        "filter",
        crate::gui::art::get("filter_inactive.png"),
        rect(search.left() + 10., y + 12., 16., 16.),
        MUTED,
    );
    let mut field = ui.child_ui(
        search.shrink2(vec2(4., 1.)).translate(vec2(0., 2.)),
        egui::Layout::left_to_right(egui::Align::Center),
    );
    field.add_space(33.);
    if app.mod_search.is_empty() {
        text(
            ui,
            search.left() + 42.,
            141.,
            "Search mods (Ctrl+F)",
            14.,
            Color32::from_gray(130),
        );
    }
    let response = field.add(
        egui::TextEdit::singleline(&mut app.mod_search)
            .font(FontId::proportional(14.))
            .desired_width(search.width() - 50.)
            .frame(false),
    );
    if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)) {
        response.request_focus();
    }
    local_dialog(ui, app);
}

fn row(
    ui: &mut egui::Ui,
    m: &mut ModEntry,
    actions: &mut Option<String>,
    command: &mut Option<(usize, String, Option<u64>)>,
) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 41.), Sense::hover());
    if !ui.is_rect_visible(r) && !m.expanded {
        return;
    }
    let c = r.center().y - 0.5;
    let left = r.left();
    let toggle = ui.interact(
        rect(
            left + if m.enabled { 21. } else { 0. },
            r.top(),
            r.width() - if m.enabled { 75. } else { 54. },
            41.,
        ),
        ui.id().with(("toggle", &m.path)),
        Sense::click(),
    );
    let details = ui.interact(
        rect(r.right() - 54., r.top(), 54., 41.),
        ui.id().with(("details", &m.path)),
        Sense::click(),
    );
    let p = ui.painter();
    p.rect_filled(
        rect(r.left(), r.top(), r.width(), r.height() - 1.),
        0.,
        if m.expanded {
            if actions.as_ref() == Some(&m.path) {
                BLACK
            } else {
                Color32::from_gray(35)
            }
        } else if toggle.hovered() || details.hovered() {
            ROW_HOVER
        } else {
            Color32::from_black_alpha(204)
        },
    );

    for i in 0..5 {
        for j in 0..2 {
            p.rect_filled(
                rect(left + 10. + j as f32 * 3., c - 7. + i as f32 * 3., 1.5, 1.5),
                0.,
                Color32::from_gray(70),
            );
        }
    }
    let check = rect(left + 25., c - 10., 20., 20.);
    p.rect_stroke(
        check.shrink(0.5),
        0.,
        Stroke::new(1_f32, Color32::from_gray(178)),
    );
    if m.enabled {
        p.rect_filled(check.shrink(4.), 0., RED);
    }
    let title = p.with_clip_rect(r.shrink2(vec2(62., 0.))).display_text(
        pos2(left + 80., c - 0.5),
        Align2::LEFT_CENTER,
        &m.display,
        FontId::proportional(14.),
        Color32::WHITE,
    );
    if m.steam_id.is_some() || m.path.starts_with("!Workshop") {
        if title.right() + 34. < r.right() - 62. {
            icon(
                ui,
                "Steam Workshop",
                crate::gui::art::get("toolbar_button_addsteammod.png"),
                rect(title.right() + 8., c - 12., 23., 23.),
                Color32::from_gray(120),
            );
        }
        let badge = pos2(r.right() - 52., c - 4.);
        let green = if m.path.starts_with("steam:") {
            Color32::from_rgb(180, 115, 38)
        } else {
            Color32::from_rgb(0, 55, 37)
        };
        p.circle_filled(badge, 4.5, green);
        p.rect_filled(
            Rect::from_center_size(badge + vec2(0., 8.), vec2(5., 5.)),
            0.,
            green,
        );
    }
    chevron(ui, pos2(r.right() - 26., c), m.expanded, TEXT);
    if toggle.on_hover_text(&m.path).clicked() {
        m.enabled = !m.enabled;
    }
    if details.clicked() {
        *actions = None;
        m.expanded = !m.expanded;
    }

    if m.expanded {
        let (detail, _) = ui.allocate_exact_size(vec2(r.width(), 224.), Sense::hover());
        let y = detail.top();
        ui.painter().rect_filled(
            detail,
            0.,
            if actions.as_ref() == Some(&m.path) {
                BLACK
            } else {
                Color32::from_gray(35)
            },
        );
        let size = m.meta["FileSystemSpaceRequired"]
            .as_u64()
            .map(|n| format!("{:.1} KB", n as f64 / 1024.))
            .unwrap_or_else(|| "–".into());
        let timestamp =
            super::news_page::mod_time(m.meta["LastUpdateDate"].as_str().unwrap_or("–"));
        let values = [
            (
                "Source:",
                if m.steam_id.is_some() {
                    "Steam Workshop (UGC)"
                } else {
                    "Local"
                },
            ),
            ("Author:", m.meta["Author"].as_str().unwrap_or("–")),
            ("Last update:", timestamp.as_str()),
            ("File size:", size.as_str()),
            (
                "Status:",
                if m.meta["IsInstalled"] == true && m.meta["IsUpdateAvailable"] == false {
                    "Ready"
                } else {
                    "Installed"
                },
            ),
            (
                "Multiplayer:",
                if m.signatures_present {
                    "Signed"
                } else {
                    "Not verified"
                },
            ),
        ];
        for (i, (key, val)) in values.iter().enumerate() {
            let cy = y + 12. + 27. * i as f32;
            ui.painter().display_text(
                pos2(380., cy),
                Align2::RIGHT_CENTER,
                key,
                FontId::proportional(14.),
                MUTED,
            );
            text(ui, 391., cy, val, 14., WHITE);
        }
        if m.signatures_present {
            let badge = pos2(447., y + 143.);
            let green = Color32::from_rgb(0, 255, 164);
            ui.painter().circle_filled(badge, 4.5, green);
            ui.painter().rect_filled(
                Rect::from_center_size(badge + vec2(0., 8.), vec2(6., 5.)),
                0.,
                green,
            );
            ui.interact(
                rect(390., y + 136., 73., 22.),
                ui.id().with(("signed", &m.path)),
                Sense::hover(),
            )
            .on_hover_text(
                "Signature files found for each addon. Server acceptance has not been verified.",
            );
        }
        let x = r.right() - 256.;
        let preview = rect(x, y - 1., 242., 162.);
        ui.painter().rect_filled(preview, 0., BLACK);
        if let Some(id) = m.steam_id {
            let key = egui::Id::new(("thumbnail", id));
            let cached = ui
                .ctx()
                .data_mut(|data| data.get_temp::<Option<egui::TextureHandle>>(key));
            let thumbnail = cached.unwrap_or_else(|| {
                let file = crate::settings::Settings::appdata_dir()
                    .join("images")
                    .join(id.to_string())
                    .join("thumbnail.jpg");
                let t = std::fs::read(file)
                    .ok()
                    .and_then(|b| image::load_from_memory(&b).ok())
                    .map(|im| {
                        let im = im.to_rgba8();
                        let pixels = egui::ColorImage::from_rgba_unmultiplied(
                            [im.width() as usize, im.height() as usize],
                            im.as_raw(),
                        );
                        ui.ctx()
                            .load_texture(id.to_string(), pixels, egui::TextureOptions::LINEAR)
                    });
                ui.ctx().data_mut(|data| data.insert_temp(key, t.clone()));
                t
            });
            if let Some(t) = thumbnail {
                let size = t.size_vec2();
                let scale = (240. / size.x).min(160. / size.y);
                ui.painter().image(
                    t.id(),
                    Rect::from_center_size(preview.center(), size * scale),
                    rect(0., 0., 1., 1.),
                    WHITE,
                );
            }
        }
        border(ui, preview, LINE);
        for (i, hint) in [
            "Open Steam Workshop",
            "Copy link or path",
            "Displays more options",
            "Collapse details",
        ]
        .iter()
        .enumerate()
        {
            let bounds = rect(x + i as f32 * 60., y + 172., 60., 42.);
            let response = hit(ui, bounds, ("mod-tool", &m.path, i));
            let c = bounds.center();
            let paint = ui.painter();
            paint.rect_filled(
                bounds,
                0.,
                Color32::from_gray(if response.hovered() { 75 } else { 35 }),
            );
            border(ui, bounds, Color32::from_gray(67));
            let stroke = Stroke::new(2_f32, WHITE);
            let line = |a: egui::Vec2, b: egui::Vec2| paint.line_segment([c + a, c + b], stroke);
            match i {
                0 => {
                    paint.add(egui::Shape::line(
                        vec![
                            c + vec2(-1., -6.),
                            c + vec2(-7., -6.),
                            c + vec2(-7., 7.),
                            c + vec2(6., 7.),
                            c + vec2(6., 1.),
                        ],
                        stroke,
                    ));
                    line(vec2(-1., 1.), vec2(8., -8.));
                    line(vec2(2., -8.), vec2(8., -8.));
                    line(vec2(8., -8.), vec2(8., -2.));
                }
                1 => {
                    for d in [-4., 4.] {
                        paint.circle_stroke(c + vec2(d, -d * 0.75), 4.5, stroke);
                    }
                    line(vec2(-4., 3.), vec2(4., -3.));
                }
                2 => {
                    for dx in [-6., 0., 6.] {
                        paint.circle_filled(c + vec2(dx, 0.), 2., WHITE);
                    }
                }
                _ => chevron(ui, c, true, WHITE),
            }
            if response.on_hover_text(*hint).clicked() {
                match i {
                    0 => {
                        if let Some(id) = m.steam_id {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(format!(
                                "https://steamcommunity.com/sharedfiles/filedetails/?id={id}"
                            )));
                        }
                    }
                    1 => ui.output_mut(|o| {
                        o.copied_text = m.steam_id.map_or_else(
                            || m.path.clone(),
                            |id| {
                                format!(
                                    "https://steamcommunity.com/sharedfiles/filedetails/?id={id}"
                                )
                            },
                        )
                    }),
                    2 => *actions = Some(m.path.clone()),
                    _ => m.expanded = false,
                }
            }
        }
        if actions.as_ref() == Some(&m.path) {
            let area = rect((x + 120.).min(r.right() - 210.), y + 214., 210., 150.);
            if let Some(idx) = menu_enabled(
                ui,
                "mod-actions",
                area,
                &[
                    "Repair",
                    "Open folder in Windows Explorer",
                    "Copy as a local mod",
                    "Copy to a folder...",
                ],
                if m.steam_id.is_some() { &[] } else { &[0] },
            ) {
                *command = Some((idx, m.path.clone(), m.steam_id));
                *actions = None;
            }
            if dismissed(ui, area.union(rect(x + 120., y + 172., 60., 42.))) {
                *actions = None;
            }
        }
    }
}

pub fn ui(ui: &mut egui::Ui, app: &mut LauncherApp) {
    ui.spacing_mut().item_spacing.y = 0.;

    toolbar(ui, app);

    let query = app.mod_search.trim().to_lowercase();
    let mut bulk = None;
    let mut move_to = None;
    let mut command = None;
    ui.spacing_mut().scroll.floating = true;
    ui.spacing_mut().scroll.bar_width = 6.;
    ui.spacing_mut().scroll.floating_width = 6.;
    ui.spacing_mut().scroll.floating_allocated_width = 0.;
    ui.spacing_mut().scroll.dormant_handle_opacity = 0.7;
    ui.painter().rect_filled(
        ui.available_rect_before_wrap(),
        0.,
        Color32::from_black_alpha(164),
    );
    egui::ScrollArea::vertical()
        .id_source("mods")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Snapshot membership for this frame so moving a row cannot draw it twice.
            let (enabled, available): (Vec<_>, Vec<_>) = app
                .mod_list
                .iter()
                .enumerate()
                .filter(|(_, m)| query.is_empty() || m.display.to_lowercase().contains(&query))
                .map(|(i, _)| i)
                .partition(|&i| app.mod_list[i].enabled);
            for (is_loaded, items) in [(true, enabled), (false, available)] {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 51.), Sense::hover());
                let title = if is_loaded {
                    "Loaded mods"
                } else {
                    "Available mods"
                };
                let heading = ui.painter().display_text(
                    pos2(r.left() + 20., r.center().y - 2.),
                    Align2::LEFT_CENTER,
                    title,
                    FontId::proportional(16.),
                    RED_HOVER,
                );
                if !items.is_empty() {
                    let badge = rect(
                        heading.right() + 10.,
                        r.center().y - 10.,
                        match items.len() {
                            0..=99 => 20.,
                            100..=999 => 30.,
                            _ => items.len().to_string().len() as f32 * 8. + 6.,
                        },
                        20.,
                    );
                    ui.painter().rect_filled(badge, 3., RED);
                    ui.painter().display_text(
                        badge.center(),
                        Align2::CENTER_CENTER,
                        items.len().to_string(),
                        FontId::proportional(13.),
                        Color32::BLACK,
                    );
                }
                let label = if is_loaded { "Unload all" } else { "Load all" };
                let width = if is_loaded { 84. } else { 72. };
                let button = rect(r.right() - width - 20., r.top() + 5., width, 40.);
                let resp = ui.interact(button, ui.id().with(label), Sense::click());
                ui.painter().rect_filled(
                    button,
                    0.,
                    if resp.hovered() {
                        ROW_HOVER
                    } else {
                        Color32::BLACK
                    },
                );
                ui.painter().rect_stroke(
                    button.shrink(0.5),
                    0.,
                    Stroke::new(1_f32, Color32::from_gray(50)),
                );
                ui.painter().display_text(
                    button.center() - vec2(0., 0.5),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(14.),
                    Color32::WHITE,
                );
                if resp.clicked() {
                    bulk = Some((!is_loaded, items.clone()));
                }
                if items.is_empty() {
                    let (empty, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 51.), Sense::hover());
                    let text = if is_loaded && query.is_empty() {
                        "Select the mods you want to load in the game here."
                    } else {
                        "No matching mods"
                    };
                    ui.painter().display_text(
                        empty.center() - vec2(0., 8.),
                        Align2::CENTER_CENTER,
                        text,
                        FontId::proportional(14.),
                        Color32::from_gray(105),
                    );
                }
                // Skip whole offscreen runs, including expanded details, without
                // allocating a response or drag target for every hidden row.
                let mut skipped = 0.;
                for idx in items {
                    let height = if app.mod_list[idx].expanded {
                        265.
                    } else {
                        41.
                    };
                    let top = ui.cursor().top() + skipped;
                    if top + height < ui.clip_rect().top() || top > ui.clip_rect().bottom() {
                        skipped += height;
                        continue;
                    }
                    if skipped > 0. {
                        ui.add_space(skipped);
                        skipped = 0.;
                    }
                    if is_loaded {
                        let start = ui.cursor().min;
                        let grip = ui
                            .interact(
                                Rect::from_min_size(start, vec2(21., 41.)),
                                ui.id().with(("move-mod", idx)),
                                Sense::drag(),
                            )
                            .on_hover_cursor(egui::CursorIcon::Grab);
                        if grip.drag_started() {
                            app.views.dragging = Some(idx);
                        }
                        if let Some(from) = app.views.dragging {
                            let line = Rect::from_min_size(start, vec2(ui.available_width(), 41.));
                            if ui.rect_contains_pointer(line) && from != idx {
                                let y = if from < idx {
                                    line.bottom()
                                } else {
                                    line.top()
                                };
                                ui.painter().hline(
                                    line.x_range(),
                                    y,
                                    Stroke::new(2_f32, RED_HOVER),
                                );
                                if ui.input(|i| i.pointer.any_released()) {
                                    move_to = Some((from, idx));
                                }
                            }
                        }
                    }
                    row(
                        ui,
                        &mut app.mod_list[idx],
                        &mut app.views.mod_actions,
                        &mut command,
                    );
                }
                if skipped > 0. {
                    ui.add_space(skipped);
                }
            }
        });
    if !ui.input(|i| i.pointer.primary_down()) {
        app.views.dragging = None;
    }
    if let Some((from, to)) = move_to {
        if from < app.mod_list.len() && to < app.mod_list.len() {
            let item = app.mod_list.remove(from);
            app.mod_list.insert(to, item);
            app.save_session();
        }
    }
    if let Some((idx, path, id)) = command {
        let source = app.paths.game_dir.join(&path);
        match idx {
            0 => {
                if let Some(id) = id {
                    match app.steam.download(id) {
                        Ok(()) => app.push_log(format!("Steam download requested: {id}")),
                        Err(e) => app.fail(e),
                    }
                }
            }
            1 => {
                if let Err(e) = std::process::Command::new("explorer.exe")
                    .arg(&source)
                    .spawn()
                {
                    app.fail(format!("Unable to open folder: {e}"));
                }
            }
            2 | 3 => {
                if let Some(destination) = if idx == 2 {
                    Some(app.views.copies_dir())
                } else {
                    app.views.pick_folder("Choose destination for the copy")
                } {
                    let tx = app.tx.clone();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let result = std::fs::create_dir_all(&destination)
                            .and_then(|_| copy_mod(&source, &destination))
                            .map_err(|e| e.to_string());
                        let _ = tx.send(super::GuiEvent::Copied(result, idx == 2));
                        ctx.request_repaint();
                    });
                }
            }
            _ => {}
        }
    }
    if !app.views.unsubscribe.is_empty() {
        egui::Window::new("Unsubscribe from Workshop items?")
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.label(format!(
                    "Steam will remove all {} DayZ subscriptions and their downloads.",
                    app.views.unsubscribe.len()
                ));
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        app.views.unsubscribe.clear();
                    }
                    if ui.button("Unsubscribe all").clicked() {
                        let items = std::mem::take(&mut app.views.unsubscribe);
                        if let Err(e) = app.steam.subscribe(items, app.tx.clone(), true) {
                            app.fail(e)
                        }
                    }
                });
            });
    }
    if let Some((state, items)) = bulk {
        for i in items {
            app.mod_list[i].enabled = state;
        }
    }
}

pub(super) fn current_ids(app: &LauncherApp) -> Vec<String> {
    app.mod_list
        .iter()
        .filter(|m| m.enabled)
        .map(|m| match m.steam_id {
            Some(id) => AddonId::Steam(id).to_token(),
            None => AddonId::Local(m.path.clone()).to_token(),
        })
        .collect()
}

fn save_active_or_new(app: &mut LauncherApp, name: Option<String>) {
    let default = name.is_none();
    let name = name.unwrap_or_else(|| "Default".to_string());
    let pi = PresetInfo {
        name: name.clone(),
        last_update: String::new(),
        ids: current_ids(app),
    };
    let saved = if default {
        presets::save_default_preset(&presets::presets_folder(), &pi)
    } else {
        presets::save_preset(&presets::presets_folder(), &pi)
    };
    match saved {
        Ok(_) => {
            app.presets = presets::load_presets(&presets::presets_folder());
            app.active_preset = (!default).then(|| name.clone());
            app.push_log(format!("preset saved: {name}"));
        }
        Err(e) => app.fail(format!("preset save failed: {e}")),
    }
}

pub(super) fn installed(mods: &mut Vec<ModEntry>, id: u64, folder: String) {
    if let Some(existing) = mods.iter_mut().find(|m| m.steam_id == Some(id)) {
        if existing.path.starts_with("steam:") {
            existing.display = format!("Workshop {id}");
        }
        existing.path = folder;
        return;
    }
    let mut m = workshop_entry(id, folder);
    m.signatures_present = has_signatures(Path::new(&m.path));
    mods.push(m);
}
fn workshop_entry(id: u64, folder: String) -> ModEntry {
    let name = std::fs::read_to_string(Path::new(&folder).join("meta.cpp"))
        .ok()
        .and_then(|s| {
            s.lines().find_map(|line| {
                line.trim()
                    .strip_prefix("name")
                    .and_then(|line| line.split('"').nth(1))
                    .map(str::to_owned)
            })
        })
        .unwrap_or_else(|| format!("Workshop {id}"));
    entry(folder, name, Some(id))
}
pub(super) fn add_local_paths(mods: &mut Vec<ModEntry>, paths: &[String]) {
    for path in paths {
        let p = Path::new(path);
        if p.is_absolute() && p.is_dir() && !mods.iter().any(|m| matches_path(m, path)) {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .trim_start_matches('@')
                .to_owned();
            let mut m = entry(path.clone(), name, None);
            m.signatures_present = has_signatures(p);
            mods.push(m);
        }
    }
}
// Index both launcher aliases once. Move entries in load order without
// repeatedly rotating the entire list. Missing entries remain selectable.
pub(super) fn select_ids(mods: &mut Vec<ModEntry>, ids: &[String]) -> Vec<String> {
    use std::collections::{HashMap, HashSet};
    let mut by_id = HashMap::new();
    let mut by_path = HashMap::new();
    for (i, m) in mods.iter().enumerate() {
        if let Some(id) = m.steam_id {
            by_id.entry(id).or_insert(i);
        }
        for p in std::iter::once(&m.path).chain(&m.aliases) {
            by_path.entry(p.to_ascii_lowercase()).or_insert(i);
        }
    }
    let mut old: Vec<_> = mods.drain(..).map(Some).collect();
    let mut missing = vec![];
    let mut seen = HashSet::new();
    for token in ids {
        let Some(key) = AddonId::parse(token) else {
            missing.push(token.clone());
            continue;
        };
        if !seen.insert(key.to_token().to_ascii_lowercase()) {
            continue;
        }
        let index = match &key {
            AddonId::Steam(id) => by_id.get(id),
            AddonId::Local(path) => by_path.get(&path.to_ascii_lowercase()),
        };
        let mut m = if let Some(&i) = index {
            let Some(m) = old[i].take() else { continue };
            if m.path.starts_with("steam:") {
                missing.push(token.clone());
            }
            m
        } else {
            missing.push(token.clone());
            match key {
                AddonId::Steam(id) => entry(
                    format!("steam:{id}"),
                    format!("Workshop {id} · download required"),
                    Some(id),
                ),
                AddonId::Local(p) => entry(p.clone(), format!("Missing local mod · {p}"), None),
            }
        };
        m.enabled = true;
        mods.push(m);
    }
    for mut m in old.into_iter().flatten() {
        if !m.path.starts_with("steam:") {
            m.enabled = false;
            mods.push(m);
        }
    }
    missing
}
pub(super) fn apply_downloads(
    mods: &mut [ModEntry],
    folders: &std::collections::HashMap<u64, String>,
) {
    for m in mods {
        if let Some(id) = m.steam_id {
            if let Some(folder) = folders.get(&id) {
                if m.path.starts_with("steam:") {
                    m.display = format!("Workshop {id}");
                }
                if m.path != *folder {
                    m.aliases
                        .push(std::mem::replace(&mut m.path, folder.clone()));
                }
            }
        }
    }
}
pub(super) fn apply_preset(app: &mut LauncherApp) {
    let ids: Vec<String> = match &app.active_preset {
        Some(name) => app
            .presets
            .iter()
            .find(|p| &p.name == name)
            .map(|p| p.ids.clone())
            .unwrap_or_default(),
        None => {
            presets::load_preset_file(&presets::default_preset_path(&presets::presets_folder()))
                .map(|p| p.ids)
                .unwrap_or_default()
        }
    };
    let unresolved = select_ids(&mut app.mod_list, &ids);
    app.push_log(format!(
        "preset applied: {} resolved, {} unresolved",
        ids.len() - unresolved.len(),
        unresolved.len()
    ));
    app.save_session();
    for u in unresolved.iter().take(5) {
        app.push_log(format!("  unresolved: {u}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn huge_selection_preserves_missing_and_duplicate_order() {
        let mut mods: Vec<_> = (1..=25000u64)
            .map(|i| entry(i.to_string(), i.to_string(), Some(i)))
            .collect();
        let mut ids: Vec<_> = (1..=50000u64).rev().map(|i| format!("steam:{i}")).collect();
        ids.push("steam:42000".into());
        let now = std::time::Instant::now();
        let missing = select_ids(&mut mods, &ids);
        println!(
            "50,000 ordered mods including 25,000 unresolved, selected in {:?}",
            now.elapsed()
        );
        assert_eq!(missing.len(), 25000);
        assert_eq!(mods.len(), 50000);
        assert!(mods
            .iter()
            .enumerate()
            .all(|(i, m)| m.enabled && m.steam_id == Some(50000 - i as u64)));
        assert_eq!(mods[0].path, "steam:50000");
        let result = select_ids(&mut mods, &["steam:42".into(), "steam:2".into()]);
        assert!(result.is_empty());
        assert_eq!(mods.iter().filter(|m| m.enabled).count(), 2);
        assert_eq!(mods[0].steam_id, Some(42));
    }
    #[test]
    fn workshop_without_junction_and_load_order() {
        let root = std::env::temp_dir().join(format!("launcher-workshop-{}", std::process::id()));
        let game = root.join("common/DayZ");
        let folder = root.join("workshop/content/221100/123");
        std::fs::create_dir_all(folder.join("addons")).unwrap();
        std::fs::write(folder.join("meta.cpp"), r#"name = "Test Mod";"#).unwrap();
        let mut mods = vec![entry("a".into(), "A".into(), Some(42))];
        let mut seen = Default::default();
        scan_workshop(&game, &mut mods, &mut seen, &Default::default());
        assert_eq!(mods.len(), 1);
        let ids = std::collections::HashSet::from([123]);
        scan_workshop(&game, &mut mods, &mut seen, &ids);
        scan_workshop(&game, &mut mods, &mut seen, &ids);
        assert_eq!(mods.len(), 2);
        let missing = select_ids(
            &mut mods,
            &["steam:123", "steam:42", "steam:123", "steam:999"].map(str::to_owned),
        );
        assert_eq!(mods[0].display, "Test Mod");
        assert_eq!(mods[1].steam_id, Some(42));
        assert_eq!(missing, ["steam:999"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn only_numeric_suffixes_are_workshop_ids() {
        assert_eq!(split_name("My_local_mod"), ("My_local_mod", None));
        assert_eq!(split_name("My_mod_123"), ("My_mod", Some(123)));
    }
    #[test]
    fn either_junction_can_select_the_same_mod() {
        let mut m = entry("!dzbl/@Mod_123".into(), "Mod".into(), Some(123));
        m.aliases.push("!Workshop/@Mod".into());
        assert!(matches_path(&m, "!workshop/@mod"));
        assert!(matches_path(&m, "!dzbl/@Mod_123"));
        assert!(!matches_path(&m, "!dzbl/@Other_123"));
    }
}

/// Copy only ordinary files and folders to a new child of the picked directory.
/// Refuse an existing destination, self-copy and nested junctions.
fn copy_mod(source: &Path, parent: &Path) -> std::io::Result<String> {
    use std::{fs, io, os::windows::fs::MetadataExt};
    fn copy_children(src: &Path, out: &Path) -> io::Result<()> {
        for file in fs::read_dir(src)? {
            let entry = file?;
            let md = fs::symlink_metadata(entry.path())?;
            if md.file_attributes() & 0x400 != 0 {
                return Err(io::Error::other("Nested links cannot be copied"));
            }
            let dest = out.join(entry.file_name());
            if md.is_dir() {
                fs::create_dir(&dest)?;
                copy_children(&entry.path(), &dest)?
            } else if md.is_file() {
                let mut from = fs::File::open(entry.path())?;
                let mut to = fs::File::create_new(dest)?;
                io::copy(&mut from, &mut to)?;
            }
        }
        Ok(())
    }
    let src = source.canonicalize()?;
    if parent.canonicalize()?.starts_with(&src) {
        return Err(io::Error::other(
            "Pick a destination outside the source folder",
        ));
    }
    let out = parent.join(source.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    fs::create_dir(&out)?;
    copy_children(&src, &out)?;
    Ok(out.display().to_string())
}
