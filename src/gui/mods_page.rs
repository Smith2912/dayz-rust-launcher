//! Mods page: port of views/mods/addonmanagement — mod list with WS/Local
//! sources, preset row (PresetLineControl), toolbar.

use super::typography::DisplayText;
use super::{chevron, icon, rect, widgets::*};
use eframe::egui;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke};
use std::path::{Path, PathBuf};

use crate::gui::{accent, accent_hover, accent_link, LauncherApp, MUTED, RED, RED_HOVER, ROW_HOVER, TEXT};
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
    pub(super) local_name: Option<String>,
}

impl ModEntry {
    pub(super) fn match_names(&self) -> Vec<String> {
        let norm = |s: &str| s.trim().trim_start_matches('@').trim().to_ascii_lowercase();
        let mut out = Vec::with_capacity(3);
        let push_unique = |vec: &mut Vec<String>, raw: &str| {
            let n = norm(raw);
            if !n.is_empty() && !vec.iter().any(|existing| existing == &n) {
                vec.push(n);
            }
        };
        push_unique(&mut out, &self.display);
        if let Some(ln) = &self.local_name {
            push_unique(&mut out, ln);
        }
        if let Some(fname) = Path::new(&self.path).file_name().and_then(|s| s.to_str()) {
            push_unique(&mut out, fname);
        }
        out
    }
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
#[cfg(test)]
pub(super) fn entry_for_test(path: &str, display: &str, local_name: Option<&str>) -> ModEntry {
    let mut m = entry(path.to_owned(), display.to_owned(), None);
    m.local_name = local_name.map(str::to_owned);
    m
}

fn is_local_mod_dir(dir: &Path) -> bool {
    dir.join("addons").is_dir()
        || dir.join("mod.cpp").is_file()
        || dir.join("meta.cpp").is_file()
        || dir.join("config.cpp").is_file()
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
        local_name: None,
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
    // Auto-discover direct `@*` local mods placed inside the DayZ game directory.
    if let Ok(entries) = std::fs::read_dir(game_dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("!Workshop") || name.eq_ignore_ascii_case("!dzbl") {
                continue;
            }
            let Some(label) = name.strip_prefix('@') else {
                continue;
            };
            let dir = e.path();
            if !dir.is_dir() || !is_local_mod_dir(&dir) || name.contains([';', '"']) {
                continue;
            }
            let target = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            if seen.contains_key(&target) {
                continue;
            }
            let mut m = entry(name.clone(), label.to_owned(), None);
            m.local_name = read_meta_name(&dir.display().to_string());
            seen.insert(target, out.len());
            out.push(m);
        }
    }
    // Merge local mods from BOTH `userDirectories` and `knownLocalMods` in vanilla Local.json.
    let local_json = json("Local.json");
    let mut local_paths = Vec::new();
    for key in ["userDirectories", "knownLocalMods"] {
        if let Some(arr) = local_json[key].as_array() {
            for p in arr.iter().filter_map(|v| v.as_str()) {
                local_paths.push(p);
            }
        }
    }
    for path in local_paths {
        let cleaned = clean_local_path(path);
        let dir = Path::new(&cleaned);
        if !dir.is_dir() {
            continue;
        }
        let target = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
        if let Some(i) = seen.get(&target) {
            let key = norm_path_key(&cleaned);
            if !out[*i].aliases.iter().any(|a| norm_path_key(a) == key)
                && norm_path_key(&out[*i].path) != key
            {
                out[*i].aliases.push(cleaned.clone());
            }
            if out[*i].local_name.is_none() {
                out[*i].local_name = read_meta_name(&cleaned);
            }
            continue;
        }
        let name = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .trim_start_matches('@')
            .to_owned();
        if let Some(pos) = out
            .iter()
            .position(|m| m.display.eq_ignore_ascii_case(&name) && m.meta.is_null())
        {
            let m = &mut out[pos];
            m.aliases.push(m.path.clone());
            m.path = cleaned.clone();
            m.steam_id = None;
            m.local_name = read_meta_name(&cleaned);
            seen.insert(target, pos);
            continue;
        }
        let mut m = entry(cleaned.clone(), name, None);
        m.local_name = read_meta_name(&cleaned);
        seen.insert(target, out.len());
        out.push(m);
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
    Some(
        game.parent()?
            .parent()?
            .join("workshop")
            .join("content")
            .join("221100"),
    )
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
    app.recompute_mod_graph();
    app.trigger_mod_graph_scan();
}

fn split_name(label: &str) -> (&str, Option<u64>) {
    if let Some((name, suffix)) = label.rsplit_once('_') {
        if let Ok(id) = suffix.parse() {
            return (name, Some(id));
        }
    }
    (label, None)
}

fn clean_local_path(raw: &str) -> String {
    let mut s = raw.trim().replace('/', "\\");
    while s.ends_with('\\') {
        let bytes = s.as_bytes();
        if bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            break;
        }
        s.pop();
    }
    s
}

fn norm_path_key(raw: &str) -> String {
    clean_local_path(raw).to_ascii_lowercase()
}

fn matches_path(m: &ModEntry, path: &str) -> bool {
    let key = norm_path_key(path);
    norm_path_key(&m.path) == key || m.aliases.iter().any(|a| norm_path_key(a) == key)
}

fn resolve_mod_dir(
    game_dir: &Path,
    path: &str,
    steam_id: Option<u64>,
    aliases: &[String],
) -> Option<PathBuf> {
    let try_one = |raw: &str| -> Option<PathBuf> {
        if raw.starts_with("steam:") {
            return None;
        }
        let cleaned = clean_local_path(raw);
        if cleaned.is_empty() {
            return None;
        }
        let candidate = game_dir.join(cleaned);
        candidate.is_dir().then_some(candidate)
    };
    if let Some(dir) = try_one(path) {
        return Some(dir);
    }
    for alias in aliases {
        if let Some(dir) = try_one(alias) {
            return Some(dir);
        }
    }
    if let Some(id) = steam_id {
        if let Some(ws) = workshop_root(game_dir) {
            let candidate = ws.join(id.to_string());
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }
    None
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
            accent_hover(),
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
                if icon_button(
                    ui,
                    rect(x + 272., 169., 22., 34.),
                    "preset-save-ok",
                    "Save preset",
                    if valid { WHITE } else { MUTED },
                    |p, c, col| draw_checkmark(p, c, 10., col),
                ) && valid
                {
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
                if icon_button(
                    ui,
                    rect(x + 294., 169., 21., 34.),
                    "preset-save-cancel",
                    "Cancel",
                    WHITE,
                    |p, c, col| draw_close_x(p, c, 4.5, col),
                ) {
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
                if icon_button(
                    ui,
                    rect(x + 270., y - 13., 25., 26.),
                    ("preset-rename", i),
                    "Rename preset",
                    WHITE,
                    draw_pencil,
                ) {
                    app.views.rename_from = Some(pi.name.clone());
                    app.preset_new_name = pi.name.clone();
                    app.views.save_as = true;
                }
                if icon_button(
                    ui,
                    rect(x + 297., y - 13., 20., 26.),
                    ("preset-delete", i),
                    "Delete preset",
                    WHITE,
                    |p, c, col| draw_close_x(p, c, 4.0, col),
                ) {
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
            if let Some(note) = &app.pack_code_notice {
                text(ui, x + 2., area.bottom() - 108., note, 12., Color32::from_rgb(0x88, 0xFF, 0xCC));
            }
            if button(ui, rect(x, area.bottom() - 94., 315., 36.), "Copy Pack Code", false) {
                copy_pack_code(ui, app);
            }
            if button(ui, rect(x, area.bottom() - 53., 315., 36.), "Import", false) {
                app.views.import_open = true;
            }
        });
    import_dialog(ui, app);
}
fn copy_pack_code(ui: &egui::Ui, app: &mut LauncherApp) {
    let ids: Vec<u64> = app
        .mod_list
        .iter()
        .filter(|m| m.enabled)
        .filter_map(|m| m.steam_id)
        .collect();
    match crate::packcode::encode(app.active_preset.as_deref(), &ids) {
        Ok(code) => {
            let len = code.len();
            ui.ctx().output_mut(|o| o.copied_text = code);
            let msg = format!("Copied {}-mod code ({len} chars).", ids.len());
            app.push_log(msg.clone());
            app.pack_code_notice = Some(msg);
        }
        Err(e) => {
            app.pack_code_notice = None;
            app.fail(format!("Pack code failed: {e}"));
        }
    }
}
pub(super) fn import_mods_from_path(app: &mut LauncherApp, path: &Path) {
    match presets::import_ids(path) {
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
            app.push_log(format!(
                "Imported {} mods from {}.",
                ids.len(),
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("mod list")
            ));
            app.recompute_mod_graph();
            app.save_session();
        }
        Err(e) => app.fail(format!("Import failed: {e}")),
    }
}
fn import_dialog(ui: &egui::Ui, app: &mut LauncherApp) {
    let mut open = app.views.import_open;
    egui::Window::new("Import preset")
        .open(&mut open)
        .show(ui.ctx(), |ui| {
            ui.label("DayZ preset (.preset2, .html) or text file of Workshop IDs");
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut app.views.import_path);
                if ui.button("Browse…").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter(
                            "DayZ mod list",
                            &["preset2", "defaultpreset2", "html", "htm", "txt"],
                        )
                        .pick_file()
                    {
                        app.views.import_path = p.display().to_string();
                    }
                }
            });
            if ui.button("Load selection").clicked() {
                let path = PathBuf::from(app.views.import_path.trim());
                import_mods_from_path(app, &path);
            }
            ui.separator();
            ui.label("Or paste a shareable Pack Code (DZPACK1:…)");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.pack_code_input)
                        .hint_text("DZPACK1:…")
                        .desired_width(280.),
                );
                if ui.button("Import Pack Code").clicked() {
                    match crate::packcode::decode(&app.pack_code_input) {
                        Ok(pack) => {
                            let ids: Vec<String> = pack
                                .ids
                                .iter()
                                .map(|id| format!("steam:{id}"))
                                .collect();
                            let missing = select_ids(&mut app.mod_list, &ids);
                            app.active_preset = None;
                            app.pack_code_input.clear();
                            app.views.import_open = false;
                            app.preset_open = false;
                            let label = pack
                                .name
                                .as_deref()
                                .unwrap_or("Pack code");
                            app.push_log(format!(
                                "Imported {label}: {} mods ({} download required).",
                                ids.len(),
                                missing.len()
                            ));
                            app.recompute_mod_graph();
                            app.save_session();
                        }
                        Err(e) => app.fail(format!("Invalid Pack Code: {e}")),
                    }
                }
            });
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
        let path = PathBuf::from(app.local_path.trim());
        let valid = path.is_absolute()
            && path.is_dir()
            && (watching || is_local_mod_dir(&path))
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
            } else {
                let _ = register_local_mod(app, &path);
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
    if r.width() >= 760. {
        let issue_count = app.mod_graph_report.issues.len();
        let dep_r = rect(x + 366., y + 6., 118., 28.);
        let (dep_label, dot_col, dep_border) = if app.mod_graph_scanning
            && app.mod_graph_report.scanned_mods == 0
        {
            ("Scanning…".to_owned(), MUTED, LINE)
        } else if issue_count == 0 {
            ("Deps OK".to_owned(), Color32::from_rgb(0x00, 0xD0, 0x84), LINE)
        } else {
            (
                format!(
                    "{issue_count} {}",
                    if issue_count == 1 { "Issue" } else { "Issues" }
                ),
                Color32::from_rgb(0xE0, 0xA8, 0x2E),
                Color32::from_rgb(0xE0, 0xA8, 0x2E),
            )
        };
        let dep_resp = hit(ui, dep_r, "deps-pill");
        p.rect_filled(dep_r, 0., if dep_resp.hovered() { LINE } else { BLACK });
        border(ui, dep_r, dep_border);
        p.circle_filled(pos2(dep_r.left() + 14., dep_r.center().y), 4., dot_col);
        p.display_text(
            pos2(dep_r.left() + 26., dep_r.center().y - 0.5),
            Align2::LEFT_CENTER,
            &dep_label,
            FontId::proportional(13.),
            WHITE,
        );
        if dep_resp
            .on_hover_text("Check mod dependencies, load order, and PBO prefix conflicts")
            .clicked()
        {
            app.mod_graph_open = true;
            app.mod_graph_notice = None;
            app.mod_graph_conflict_menu = None;
            app.mod_graph_resolve_menu = false;
            app.recompute_mod_graph();
            if !app.offline() {
                app.trigger_mod_graph_scan();
            }
        }
        if button(ui, rect(x + 492., y + 6., 106., 28.), "Disk Cleaner", false) {
            app.cleaner_open = true;
            app.start_disk_cleaner_scan();
        }
        if r.width() >= 870. {
            let n_upd = app.downloads.update_count;
            let upd_r = rect(x + 606., y + 6., 104., 28.);
            let upd_label = if n_upd > 0 {
                format!("Updates ({n_upd})")
            } else {
                "Updates".to_owned()
            };
            let upd_resp = hit(ui, upd_r, "updates-btn");
            p.rect_filled(upd_r, 0., if upd_resp.hovered() { LINE } else { BLACK });
            border(
                ui,
                upd_r,
                if n_upd > 0 {
                    Color32::from_rgb(0xE0, 0xA8, 0x2E)
                } else {
                    LINE
                },
            );
            if n_upd > 0 {
                p.circle_filled(
                    pos2(upd_r.left() + 12., upd_r.center().y),
                    3.5,
                    Color32::from_rgb(0xE0, 0xA8, 0x2E),
                );
            }
            p.display_text(
                pos2(
                    if n_upd > 0 {
                        upd_r.center().x + 5.
                    } else {
                        upd_r.center().x
                    },
                    upd_r.center().y - 0.5,
                ),
                Align2::CENTER_CENTER,
                &upd_label,
                FontId::proportional(13.),
                WHITE,
            );
            if upd_resp
                .on_hover_text("View outdated and recently updated Workshop mods")
                .clicked()
            {
                app.updates_modal_open = true;
                app.refresh_mod_timestamps();
            }
        }
    }
    if app.views.more {
        let area = rect(x + 278., y + 40., 285., 302.);
        if let Some(idx) = menu_enabled(
            ui,
            "mods-menu",
            area,
            &[
                "Unsubscribe all Steam Workshop mods",
                "Export list of mods to a file...",
                "Import list of mods from a file...",
                "Add watched folder...",
                "Copy Pack Code (Discord)",
                "Check Dependencies & Conflicts",
                "Workshop Disk Cleaner...",
                "Recent Workshop Updates...",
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
                3 => {
                    app.page = super::Page::Options;
                    app.views.mods_options = true;
                    app.local_open = true;
                }
                4 => copy_pack_code(ui, app),
                5 => {
                    app.mod_graph_open = true;
                    app.mod_graph_notice = None;
                    app.recompute_mod_graph();
                    if !app.offline() {
                        app.trigger_mod_graph_scan();
                    }
                }
                6 => {
                    app.cleaner_open = true;
                    app.start_disk_cleaner_scan();
                }
                _ => {
                    app.updates_modal_open = true;
                    app.refresh_mod_timestamps();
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

#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut egui::Ui,
    m: &mut ModEntry,
    actions: &mut Option<String>,
    command: &mut Option<(usize, String, Option<u64>)>,
    dl: Option<&super::downloads::ItemDownload>,
    warnings: Option<&[String]>,
    update_id: &mut Option<u64>,
    toggled: &mut bool,
    open_graph: &mut bool,
) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 41.), Sense::hover());
    if !ui.is_rect_visible(r) && !m.expanded {
        return;
    }
    let c = r.center().y - 0.5;
    let left = r.left();
    let has_warnings = warnings.is_some_and(|w| !w.is_empty());
    let mut toggle_right = r.right() - 54.;
    if let Some(d) = dl {
        if d.downloading || d.pending {
            toggle_right = (r.right() - 70. - 152.).min(toggle_right);
        } else if d.needs_update {
            toggle_right = (r.right() - 70. - 76.).min(toggle_right);
        }
    }
    if has_warnings {
        let mut badge_right = r.right() - 70.;
        if let Some(d) = dl {
            if d.downloading || d.pending {
                badge_right -= 152.;
            } else if d.needs_update {
                badge_right -= 76.;
            }
        }
        toggle_right = toggle_right.min(badge_right - 28.);
    }
    let toggle_left = left + if m.enabled { 21. } else { 0. };
    let toggle = ui.interact(
        rect(toggle_left, r.top(), (toggle_right - toggle_left).max(40.), 41.),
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
        p.rect_filled(check.shrink(4.), 0., accent());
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
    let mut right_cursor = r.right() - 70.;
    if let Some(d) = dl {
        if d.downloading || d.pending {
            let bar = rect(right_cursor - 144., c - 9., 140., 18.);
            p.rect_filled(bar, 0., Color32::from_gray(24));
            let frac = if d.total > 0 {
                (d.downloaded as f32 / d.total as f32).clamp(0., 1.)
            } else {
                0.
            };
            if frac > 0. {
                p.rect_filled(
                    rect(bar.left(), bar.top(), bar.width() * frac, bar.height()),
                    0.,
                    accent(),
                );
            }
            border(ui, bar, LINE);
            let label = if d.downloading && d.total > 0 {
                if d.speed_bps >= 1024. {
                    format!(
                        "{:.0}% · {}",
                        frac * 100.,
                        super::downloads::format_speed(d.speed_bps)
                    )
                } else {
                    format!("{:.0}%", frac * 100.)
                }
            } else if d.downloading {
                "Downloading…".to_owned()
            } else {
                "Queued".to_owned()
            };
            p.display_text(
                bar.center() - vec2(0., 0.5),
                Align2::CENTER_CENTER,
                &label,
                FontId::proportional(11.),
                WHITE,
            );
            right_cursor -= 152.;
        } else if d.needs_update {
            let upd = rect(right_cursor - 68., c - 11., 64., 22.);
            let resp = hit(ui, upd, ("upd-mod", d.id));
            p.rect_filled(
                upd,
                0.,
                if resp.hovered() {
                    Color32::from_rgb(0x9A, 0x62, 0x10)
                } else {
                    Color32::from_rgb(0x6E, 0x44, 0x0B)
                },
            );
            border(ui, upd, Color32::from_rgb(0xE0, 0xA8, 0x2E));
            p.display_text(
                upd.center() - vec2(0., 0.5),
                Align2::CENTER_CENTER,
                "Update",
                FontId::proportional(11.5),
                WHITE,
            );
            if resp.clicked() {
                *update_id = Some(d.id);
            }
            right_cursor -= 76.;
        }
    }
    if let Some(ws) = warnings.filter(|w| !w.is_empty()) {
        let warn_r = rect(right_cursor - 24., c - 10., 20., 20.);
        p.rect_filled(warn_r, 3., Color32::from_rgb(0x52, 0x2C, 0x08));
        border(ui, warn_r, Color32::from_rgb(0xE0, 0xA8, 0x2E));
        p.display_text(
            warn_r.center() - vec2(0., 0.5),
            Align2::CENTER_CENTER,
            "!",
            FontId::proportional(13.),
            Color32::from_rgb(0xFF, 0xD2, 0x6A),
        );
        let warn_resp = ui
            .interact(warn_r, ui.id().with(("mod-warn", &m.path)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!(
                "{}\n\nClick to open Dependencies & Conflicts",
                ws.join("\n")
            ));
        if warn_resp.clicked() {
            *open_graph = true;
        }
    }
    chevron(ui, pos2(r.right() - 26., c), m.expanded, TEXT);
    if toggle.on_hover_text(&m.path).clicked() {
        m.enabled = !m.enabled;
        *toggled = true;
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
            if m.steam_id.is_some() {
                "Open Steam Workshop"
            } else {
                "Open folder in Windows Explorer"
            },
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
                        } else {
                            *command = Some((1, m.path.clone(), m.steam_id));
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
            let area = rect((x + 120.).min(r.right() - 246.), y + 214., 246., 150.);
            let mut disabled = Vec::new();
            if m.steam_id.is_none() {
                disabled.push(0);
            }
            if m.path.starts_with("steam:") {
                disabled.extend([1, 2, 3]);
            }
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
                &disabled,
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

    if app.downloads.has_activity() {
        let (banner, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::hover());
        let p = ui.painter();
        p.rect_filled(banner, 0., Color32::from_gray(18));
        let frac = if app.downloads.total_bytes > 0 {
            (app.downloads.total_downloaded as f32 / app.downloads.total_bytes as f32)
                .clamp(0., 1.)
        } else {
            0.
        };
        if frac > 0. {
            p.rect_filled(
                rect(
                    banner.left(),
                    banner.bottom() - 3.,
                    banner.width() * frac,
                    3.,
                ),
                0.,
                accent_hover(),
            );
        }
        let msg = app
            .downloads
            .footer_summary()
            .unwrap_or_else(|| "Downloading Workshop mods…".to_owned());
        text(ui, banner.left() + 18., banner.center().y - 1., msg, 13., TEXT);
    }

    let query = app.mod_search.trim().to_lowercase();
    let mut bulk = None;
    let mut move_to = None;
    let mut command = None;
    let mut toggled = false;
    let mut update_id = None;
    let mut open_graph = false;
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
                    accent_link(),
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
                    ui.painter().rect_filled(badge, 3., accent());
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
                                    Stroke::new(2_f32, accent_hover()),
                                );
                                if ui.input(|i| i.pointer.any_released()) {
                                    move_to = Some((from, idx));
                                }
                            }
                        }
                    }
                    let dl = app.mod_list[idx]
                        .steam_id
                        .and_then(|id| app.downloads.get(id));
                    let warnings = app
                        .mod_graph_report
                        .mod_warnings
                        .get(&idx)
                        .map(Vec::as_slice);
                    row(
                        ui,
                        &mut app.mod_list[idx],
                        &mut app.views.mod_actions,
                        &mut command,
                        dl,
                        warnings,
                        &mut update_id,
                        &mut toggled,
                        &mut open_graph,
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
            app.recompute_mod_graph();
            app.save_session();
        }
    }
    if let Some(id) = update_id {
        match app.steam.download(id) {
            Ok(()) => app.push_log(format!("Steam update requested: {id}")),
            Err(e) => app.fail(e),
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
                let aliases: Vec<String> = app
                    .mod_list
                    .iter()
                    .find(|m| matches_path(m, &path) || (id.is_some() && m.steam_id == id))
                    .map(|m| m.aliases.clone())
                    .unwrap_or_default();
                match resolve_mod_dir(&app.paths.game_dir, &path, id, &aliases) {
                    Some(dir) => {
                        if let Err(e) = crate::winproc::open_folder_in_explorer(&dir) {
                            app.fail(e);
                        }
                    }
                    None => {
                        app.fail("Mod folder was not found on disk (download the mod first).");
                    }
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
        toggled = true;
    }
    if toggled {
        app.recompute_mod_graph();
    }
    if open_graph {
        app.mod_graph_open = true;
        app.mod_graph_notice = None;
        app.mod_graph_conflict_menu = None;
        app.mod_graph_resolve_menu = false;
        app.recompute_mod_graph();
    }
    if app.mod_graph_open {
        mod_graph_modal(ui.ctx(), app);
    }
    if app.cleaner_open {
        disk_cleaner_modal(ui.ctx(), app);
    }
    if app.updates_modal_open {
        workshop_updates_modal(ui.ctx(), app);
    }
}

fn workshop_updates_modal(ctx: &egui::Context, app: &mut LauncherApp) {
    let screen = ctx.screen_rect();
    let mut close = false;
    let mut refresh = false;
    let mut queue_ids: Vec<u64> = Vec::new();
    let outdated = app.downloads.outdated_ids();
    let outdated_set: rustc_hash::FxHashSet<u64> = outdated.iter().copied().collect();
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let mut rows: Vec<(u64, String, bool, u32)> = Vec::new();
    for m in &app.mod_list {
        let Some(id) = m.steam_id else {
            continue;
        };
        if m.path.starts_with("steam:") {
            continue;
        }
        let is_out = outdated_set.contains(&id);
        let ts = app.mod_timestamps.get(&id).copied().unwrap_or(0);
        rows.push((id, m.display.clone(), is_out, ts));
    }
    rows.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| b.3.cmp(&a.3))
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });

    egui::Area::new(egui::Id::new("workshop-updates-modal"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(0., 0.))
        .show(ctx, |ui| {
            ui.painter()
                .rect_filled(screen, 0., Color32::from_rgba_unmultiplied(0, 0, 0, 170));
            ui.interact(screen, egui::Id::new("updates-scrim"), Sense::click());
            let w = (screen.width() - 160.).clamp(580., 860.);
            let h = (screen.height() - 130.).clamp(380., 620.);
            let r = Rect::from_center_size(screen.center(), vec2(w, h));
            let x = r.left();
            ui.painter().rect_filled(r, 0., Color32::from_gray(18));
            border(ui, r, LINE);
            ui.painter()
                .rect_filled(rect(x, r.top(), w, 46.), 0., Color32::from_gray(28));
            text(
                ui,
                x + 16.,
                r.top() + 23.,
                "Workshop Updates & Recently Updated Mods",
                16.,
                WHITE,
            );
            let hdr_stat = if outdated.is_empty() {
                "All installed mods up to date".to_owned()
            } else {
                format!("{} update(s) available", outdated.len())
            };
            ui.painter().display_text(
                pos2(r.right() - 16., r.top() + 23.),
                Align2::RIGHT_CENTER,
                &hdr_stat,
                FontId::proportional(13.),
                if outdated.is_empty() {
                    Color32::from_rgb(0x00, 0xD0, 0x84)
                } else {
                    Color32::from_rgb(0xE0, 0xA8, 0x2E)
                },
            );

            let list_r = rect(x + 14., r.top() + 58., w - 28., h - 120.);
            ui.painter().rect_filled(list_r, 0., Color32::from_gray(12));
            border(ui, list_r, LINE);
            ui.allocate_ui_at_rect(list_r.shrink(4.), |ui| {
                egui::ScrollArea::vertical()
                    .id_source("workshop-updates-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if rows.is_empty() {
                            let (er, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 60.),
                                Sense::hover(),
                            );
                            ui.painter().display_text(
                                er.center(),
                                Align2::CENTER_CENTER,
                                "No installed Workshop mods found.",
                                FontId::proportional(13.5),
                                MUTED,
                            );
                        }
                        for (id, name, is_out, ts) in &rows {
                            let (row_r, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 34.),
                                Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                row_r,
                                0.,
                                if *is_out {
                                    Color32::from_rgb(0x2A, 0x1E, 0x08)
                                } else {
                                    Color32::from_gray(16)
                                },
                            );
                            ui.painter().hline(
                                row_r.x_range(),
                                row_r.bottom() - 1.,
                                Stroke::new(1.0_f32, Color32::from_gray(30)),
                            );
                            ui.painter()
                                .with_clip_rect(rect(
                                    row_r.left() + 8.,
                                    row_r.top(),
                                    (row_r.width() - 290.).max(80.),
                                    row_r.height(),
                                ))
                                .display_text(
                                    pos2(row_r.left() + 10., row_r.center().y),
                                    Align2::LEFT_CENTER,
                                    name,
                                    FontId::proportional(13.),
                                    TEXT,
                                );
                            if *is_out {
                                let pill = rect(row_r.right() - 180., row_r.center().y - 9., 68., 18.);
                                ui.painter()
                                    .rect_filled(pill, 3., Color32::from_rgb(0x52, 0x34, 0x0A));
                                border(ui, pill, Color32::from_rgb(0xE0, 0xA8, 0x2E));
                                ui.painter().display_text(
                                    pill.center() - vec2(0., 0.5),
                                    Align2::CENTER_CENTER,
                                    "Outdated",
                                    FontId::proportional(10.5),
                                    WHITE,
                                );
                                if button(
                                    ui,
                                    rect(row_r.right() - 102., row_r.center().y - 12., 92., 24.),
                                    "Update",
                                    true,
                                ) {
                                    queue_ids.push(*id);
                                }
                            } else {
                                let age = super::downloads::format_relative_age(*ts, now_unix);
                                ui.painter().display_text(
                                    pos2(row_r.right() - 12., row_r.center().y),
                                    Align2::RIGHT_CENTER,
                                    &age,
                                    FontId::proportional(12.),
                                    MUTED,
                                );
                            }
                        }
                    });
            });

            let by = r.bottom() - 48.;
            if button(ui, rect(x + 14., by, 108., 34.), "Refresh", false) {
                refresh = true;
            }
            if !outdated.is_empty()
                && button(
                    ui,
                    rect(x + 132., by, 156., 34.),
                    &format!("Update All ({})", outdated.len()),
                    true,
                )
            {
                queue_ids = outdated.clone();
            }
            if button(ui, rect(r.right() - 108., by, 94., 34.), "Close", false)
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                close = true;
            }
        });

    if refresh {
        app.refresh_mod_timestamps();
    }
    if !queue_ids.is_empty() && !app.offline() {
        let mut ok_count = 0usize;
        for id in queue_ids {
            match app.steam.download(id) {
                Ok(()) => ok_count += 1,
                Err(e) => app.push_log(format!("Update queue failed for {id}: {e}")),
            }
        }
        if ok_count > 0 {
            app.push_log(format!("Queued {ok_count} Workshop mod update(s) in Steam."));
        }
    }
    if close {
        app.updates_modal_open = false;
    }
}

fn is_workshop_mod(m: &ModEntry) -> bool {
    m.steam_id.is_some()
        || m.path.starts_with("!Workshop")
        || m.path.to_ascii_lowercase().starts_with("!dzbl\\")
        || m.path.starts_with("steam:")
}

fn mod_graph_modal(ctx: &egui::Context, app: &mut LauncherApp) {
    use crate::mod_graph::{ConflictStrategy, ModIssue};
    let screen = ctx.screen_rect();
    let mut close = false;
    let mut rescan = false;
    let mut enable_path: Option<String> = None;
    let mut fix_all = false;
    let mut fix_single: Option<(String, String)> = None;
    let mut disable_paths: Vec<String> = Vec::new();
    let mut resolve_strategy: Option<ConflictStrategy> = None;
    let mut do_undo = false;
    let mut conflict_toggle: Option<usize> = None;
    let mut conflict_anchor: Option<Rect> = None;
    let mut conflict_menu_items: Vec<(String, Vec<String>)> = Vec::new();
    let mut resolve_anchor: Option<Rect> = None;
    let mut resolve_toggle = false;
    let mut has_mixed_collision = false;

    if let Some(ci) = app.mod_graph_conflict_menu {
        let valid = matches!(
            app.mod_graph_report.issues.get(ci),
            Some(ModIssue::PrefixCollision { .. } | ModIssue::PatchCollision { .. })
        );
        if !valid || app.mod_graph_scanning {
            app.mod_graph_conflict_menu = None;
        }
    }
    if app.mod_graph_scanning || app.mod_graph_report.collision_count() == 0 {
        app.mod_graph_resolve_menu = false;
    }

    for issue in &app.mod_graph_report.issues {
        if let ModIssue::PrefixCollision { mods, .. } | ModIssue::PatchCollision { mods, .. } = issue
        {
            let mut has_ws = false;
            let mut has_local = false;
            for &(mi, _) in mods {
                if let Some(m) = app.mod_list.get(mi) {
                    if is_workshop_mod(m) {
                        has_ws = true;
                    } else {
                        has_local = true;
                    }
                }
            }
            if has_ws && has_local {
                has_mixed_collision = true;
                break;
            }
        }
    }

    let any_popup_open = app.mod_graph_conflict_menu.is_some() || app.mod_graph_resolve_menu;

    egui::Area::new(egui::Id::new("mod-graph-modal"))
        .fixed_pos(screen.min)
        .movable(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (bg, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            shade(ui, bg, 185);
            let box_w = 820.0_f32.min((screen.width() - 40.).max(400.));
            let box_h = 460.0_f32.min((screen.height() - 60.).max(300.));
            let r = Rect::from_center_size(screen.center(), vec2(box_w, box_h));
            let x = r.left();
            let y = r.top();
            ui.painter().rect_filled(r, 0., Color32::from_gray(17));
            border(
                ui,
                r,
                if app.mod_graph_report.issues.is_empty() {
                    LINE
                } else {
                    Color32::from_rgb(0xE0, 0xA8, 0x2E)
                },
            );
            ui.painter()
                .rect_filled(rect(x, y, box_w, 40.), 0., Color32::from_gray(28));
            text(ui, x + 16., y + 20., "Mod Dependencies & PBO Conflicts", 16., WHITE);
            let sub = if app.mod_graph_scanning {
                "Scanning PBO headers…".to_owned()
            } else if app.mod_graph_report.issues.is_empty() {
                format!(
                    "{} mods · {} PBOs · All clear",
                    app.mod_graph_report.scanned_mods, app.mod_graph_report.scanned_pbos
                )
            } else {
                let mut parts: Vec<String> = Vec::new();
                let miss = app.mod_graph_report.missing_count();
                let ord = app.mod_graph_report.load_order_count();
                let col = app.mod_graph_report.collision_count();
                if miss > 0 {
                    parts.push(format!("{miss} missing"));
                }
                if ord > 0 {
                    parts.push(format!("{ord} order"));
                }
                if col > 0 {
                    parts.push(format!(
                        "{col} duplicate {}",
                        if col == 1 { "conflict" } else { "conflicts" }
                    ));
                }
                format!(
                    "{} mods · {} PBOs · {}",
                    app.mod_graph_report.scanned_mods,
                    app.mod_graph_report.scanned_pbos,
                    parts.join(" · ")
                )
            };
            ui.painter().display_text(
                pos2(r.right() - 44., y + 20.),
                Align2::RIGHT_CENTER,
                &sub,
                FontId::proportional(12.5),
                MUTED,
            );
            if hit(ui, rect(r.right() - 36., y, 36., 40.), "mg-close").clicked() {
                close = true;
            }
            for dir in [-1., 1.] {
                let c = pos2(r.right() - 18., y + 20.);
                ui.painter().line_segment(
                    [c + vec2(-5., -5. * dir), c + vec2(5., 5. * dir)],
                    Stroke::new(2.0_f32, WHITE),
                );
            }

            let list_h = box_h - if app.mod_graph_notice.is_some() { 144. } else { 114. };
            let list_r = rect(x + 14., y + 52., box_w - 28., list_h);
            ui.painter().rect_filled(list_r, 0., Color32::from_gray(11));
            border(ui, list_r, LINE);
            let mut inner = ui.child_ui_with_id_source(
                list_r.shrink(8.),
                egui::Layout::top_down(egui::Align::Min),
                "mg-scroll",
            );
            egui::ScrollArea::vertical()
                .id_source("mg-issues-list")
                .auto_shrink([false, false])
                .show(&mut inner, |ui| {
                    if app.mod_graph_report.issues.is_empty() {
                        ui.add_space(24.);
                        ui.label(
                            egui::RichText::new(if app.mod_graph_scanning {
                                "Scanning installed mod PBO headers in the background…"
                            } else {
                                "No dependency or PBO conflicts found across your loaded mods."
                            })
                            .color(Color32::from_rgb(0x88, 0xFF, 0xCC))
                            .size(14.),
                        );
                        return;
                    }
                    fn text_clipped(
                        ui: &egui::Ui,
                        clip_right: f32,
                        tx: f32,
                        ty: f32,
                        value: impl AsRef<str>,
                        size: f32,
                        color: Color32,
                    ) {
                        let clip = rect(tx, ty - size, (clip_right - tx).max(16.), size * 2.2);
                        ui.painter().with_clip_rect(clip).display_text(
                            pos2(tx, ty),
                            Align2::LEFT_CENTER,
                            value.as_ref(),
                            FontId::proportional(size),
                            color,
                        );
                    }
                    fn format_conflict_mods(
                        mods: &[(usize, String)],
                        two_fmt: fn(&str, &str) -> String,
                        many_prefix: &str,
                    ) -> (String, Option<String>) {
                        if mods.len() == 2 {
                            return (two_fmt(&mods[0].1, &mods[1].1), None);
                        }
                        let full = mods
                            .iter()
                            .map(|(_, n)| format!("\"{n}\""))
                            .collect::<Vec<_>>()
                            .join(", ");
                        let mut shown: Vec<String> = Vec::new();
                        let mut len_acc = many_prefix.len();
                        for (_, n) in mods {
                            let part = format!("\"{n}\"");
                            let extra = part.len() + if shown.is_empty() { 0 } else { 2 };
                            if shown.len() >= 2 && (shown.len() >= 3 || len_acc + extra > 90) {
                                break;
                            }
                            len_acc += extra;
                            shown.push(part);
                        }
                        let remaining = mods.len().saturating_sub(shown.len());
                        let subtitle = if remaining > 0 {
                            format!("{many_prefix}{} (+{remaining} more)", shown.join(", "))
                        } else {
                            format!("{many_prefix}{}", shown.join(", "))
                        };
                        (subtitle, (mods.len() > 2).then_some(full))
                    }
                    fn format_item_preview(items: &[String], max_items: usize) -> String {
                        let shown: Vec<String> = items
                            .iter()
                            .take(max_items)
                            .map(|s| format!("\"{s}\""))
                            .collect();
                        let extra = items.len().saturating_sub(shown.len());
                        if extra > 0 {
                            format!("{}… (+{extra} more)", shown.join(", "))
                        } else {
                            shown.join(", ")
                        }
                    }
                    struct CollisionLabels {
                        singular_title: &'static str,
                        plural_title: &'static str,
                        two_singular_fmt: fn(&str, &str) -> String,
                        many_singular_prefix: &'static str,
                        hover_mods_heading: &'static str,
                        hover_items_heading: &'static str,
                    }
                    #[allow(clippy::too_many_arguments)]
                    fn render_collision_row(
                        ui: &mut egui::Ui,
                        row_r: Rect,
                        row_resp: egui::Response,
                        idx: usize,
                        scanning: bool,
                        items: &[String],
                        mods: &[(usize, String)],
                        labels: CollisionLabels,
                    ) -> bool {
                        let (title, mut subtitle, hover) = if items.len() == 1 {
                            let item = &items[0];
                            let title = if mods.len() > 2 {
                                format!(
                                    "{}: \"{item}\" ({} mods)",
                                    labels.singular_title,
                                    mods.len()
                                )
                            } else {
                                format!("{}: \"{item}\"", labels.singular_title)
                            };
                            let (subtitle, full_mods) = format_conflict_mods(
                                mods,
                                labels.two_singular_fmt,
                                labels.many_singular_prefix,
                            );
                            let hover = full_mods.map(|full| {
                                format!("{} \"{item}\":\n{full}", labels.hover_mods_heading)
                            });
                            (title, subtitle, hover)
                        } else {
                            let title = if mods.len() > 2 {
                                format!(
                                    "{}: {} shared ({} mods)",
                                    labels.plural_title,
                                    items.len(),
                                    mods.len()
                                )
                            } else {
                                format!("{}: {} shared", labels.plural_title, items.len())
                            };
                            let (short_mods, full_mods_opt) = format_conflict_mods(
                                mods,
                                |a, b| format!("Both \"{a}\" and \"{b}\""),
                                "",
                            );
                            let full_mods = full_mods_opt.unwrap_or_else(|| {
                                mods.iter()
                                    .map(|(_, n)| format!("\"{n}\""))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            });
                            let extra = items.len().saturating_sub(1);
                            let subtitle = if mods.len() == 2 {
                                format!("{short_mods} share \"{}\" (+{extra} more)", items[0])
                            } else {
                                format!("{short_mods} (\"{}\", +{extra} more)", items[0])
                            };
                            let hover = format!(
                                "Mods:\n{full_mods}\n\n{}:\n{}",
                                labels.hover_items_heading,
                                format_item_preview(items, 16)
                            );
                            (title, subtitle, Some(hover))
                        };
                        let hint = if mods.len() == 2 {
                            " — disable one"
                        } else {
                            " — keep only one"
                        };
                        if subtitle.len() + hint.len() <= 96 {
                            subtitle.push_str(hint);
                        }
                        let clip_right = if scanning {
                            row_r.right() - 10.
                        } else {
                            row_r.right() - 108.
                        };
                        text_clipped(
                            ui,
                            clip_right,
                            row_r.left() + 10.,
                            row_r.center().y - 8.,
                            title,
                            13.,
                            Color32::from_rgb(0xFF, 0x99, 0x44),
                        );
                        text_clipped(
                            ui,
                            clip_right,
                            row_r.left() + 10.,
                            row_r.center().y + 9.,
                            subtitle,
                            12.,
                            MUTED,
                        );
                        if let Some(tip) = hover {
                            row_resp.on_hover_text(tip);
                        }
                        if !scanning {
                            let btn_r = rect(row_r.right() - 98., row_r.center().y - 12., 88., 24.);
                            let resp = hit(ui, btn_r, ("mg-disable", idx));
                            ui.painter().rect_filled(
                                btn_r,
                                0.,
                                if resp.hovered() { LINE } else { BLACK },
                            );
                            border(ui, btn_r, LINE);
                            ui.painter().display_text(
                                btn_r.center() - vec2(0., 1.),
                                Align2::CENTER_CENTER,
                                "Disable…",
                                FontId::proportional(13.),
                                WHITE,
                            );
                            return resp.clicked();
                        }
                        false
                    }

                    for (idx, issue) in app.mod_graph_report.issues.iter().enumerate() {
                        let (row_r, row_resp) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
                        ui.painter().rect_filled(
                            row_r.shrink2(vec2(0., 2.)),
                            0.,
                            Color32::from_gray(22),
                        );
                        match issue {
                            ModIssue::MissingDependency {
                                mod_name,
                                addon,
                                provider,
                                ..
                            } => {
                                let clip_right = if !app.mod_graph_scanning && provider.is_some() {
                                    row_r.right() - 130.
                                } else {
                                    row_r.right() - 10.
                                };
                                text_clipped(
                                    ui,
                                    clip_right,
                                    row_r.left() + 10.,
                                    row_r.center().y - 8.,
                                    format!("Missing dependency in \"{mod_name}\""),
                                    13.,
                                    RED_HOVER,
                                );
                                text_clipped(
                                    ui,
                                    clip_right,
                                    row_r.left() + 10.,
                                    row_r.center().y + 9.,
                                    match provider {
                                        Some((_, pname)) => {
                                            format!("Needs \"{addon}\" (provided by installed mod \"{pname}\")")
                                        }
                                        None => format!("Needs \"{addon}\" (not installed locally)"),
                                    },
                                    12.,
                                    MUTED,
                                );
                                if !app.mod_graph_scanning {
                                    if let Some((pidx, _)) = provider {
                                        if button(
                                            ui,
                                            rect(row_r.right() - 122., row_r.center().y - 12., 112., 24.),
                                            "Enable Provider",
                                            true,
                                        ) {
                                            enable_path =
                                                app.mod_list.get(*pidx).map(|m| m.path.clone());
                                        }
                                    }
                                }
                            }
                            ModIssue::LoadOrder {
                                mod_idx,
                                mod_name,
                                addon,
                                dep_idx,
                                dep_name,
                            } => {
                                let clip_right = if app.mod_graph_scanning {
                                    row_r.right() - 10.
                                } else {
                                    row_r.right() - 106.
                                };
                                text_clipped(
                                    ui,
                                    clip_right,
                                    row_r.left() + 10.,
                                    row_r.center().y - 8.,
                                    format!("Load order: \"{mod_name}\" loads before \"{dep_name}\""),
                                    13.,
                                    Color32::from_rgb(0xFF, 0xC6, 0x5C),
                                );
                                text_clipped(
                                    ui,
                                    clip_right,
                                    row_r.left() + 10.,
                                    row_r.center().y + 9.,
                                    format!("Requires addon \"{addon}\""),
                                    12.,
                                    MUTED,
                                );
                                if !app.mod_graph_scanning
                                    && button(
                                        ui,
                                        rect(row_r.right() - 98., row_r.center().y - 12., 88., 24.),
                                        "Fix Order",
                                        false,
                                    )
                                {
                                    fix_single = match (
                                        app.mod_list.get(*dep_idx),
                                        app.mod_list.get(*mod_idx),
                                    ) {
                                        (Some(dep), Some(user)) => {
                                            Some((dep.path.clone(), user.path.clone()))
                                        }
                                        _ => None,
                                    };
                                }
                            }
                            ModIssue::PrefixCollision { prefixes, mods } => {
                                let btn_r = rect(row_r.right() - 98., row_r.center().y - 12., 88., 24.);
                                let clicked = render_collision_row(
                                    ui,
                                    row_r,
                                    row_resp,
                                    idx,
                                    app.mod_graph_scanning,
                                    prefixes,
                                    mods,
                                    CollisionLabels {
                                        singular_title: "PBO prefix conflict",
                                        plural_title: "PBO prefix conflicts",
                                        two_singular_fmt: |a, b| {
                                            format!("Both \"{a}\" and \"{b}\" claim this prefix")
                                        },
                                        many_singular_prefix: "Claimed by ",
                                        hover_mods_heading: "Mods claiming",
                                        hover_items_heading: "Shared prefixes",
                                    },
                                );
                                if clicked {
                                    conflict_toggle = Some(idx);
                                }
                                if app.mod_graph_conflict_menu == Some(idx) {
                                    conflict_anchor = Some(btn_r);
                                    for (pos, &(mi, ref mname)) in mods.iter().enumerate() {
                                        let kind_label = app
                                            .mod_list
                                            .get(mi)
                                            .map(|m| if is_workshop_mod(m) { "Workshop" } else { "Local" })
                                            .unwrap_or("Local");
                                        if mods.len() == 2 {
                                            if let Some(p) = app.mod_list.get(mi).map(|m| m.path.clone()) {
                                                conflict_menu_items.push((
                                                    format!("Disable \"{mname}\" ({kind_label})"),
                                                    vec![p],
                                                ));
                                            }
                                        } else {
                                            let others: Vec<String> = mods
                                                .iter()
                                                .enumerate()
                                                .filter(|(k, _)| *k != pos)
                                                .filter_map(|(_, &(oi, _))| {
                                                    app.mod_list.get(oi).map(|m| m.path.clone())
                                                })
                                                .collect();
                                            conflict_menu_items.push((
                                                format!("Keep only \"{mname}\" ({kind_label})"),
                                                others,
                                            ));
                                        }
                                    }
                                }
                            }
                            ModIssue::PatchCollision { patches, mods } => {
                                let btn_r = rect(row_r.right() - 98., row_r.center().y - 12., 88., 24.);
                                let clicked = render_collision_row(
                                    ui,
                                    row_r,
                                    row_resp,
                                    idx,
                                    app.mod_graph_scanning,
                                    patches,
                                    mods,
                                    CollisionLabels {
                                        singular_title: "Duplicate CfgPatches class",
                                        plural_title: "Duplicate CfgPatches classes",
                                        two_singular_fmt: |a, b| {
                                            format!("Declared in both \"{a}\" and \"{b}\"")
                                        },
                                        many_singular_prefix: "Declared in ",
                                        hover_mods_heading: "Mods declaring",
                                        hover_items_heading: "Shared classes",
                                    },
                                );
                                if clicked {
                                    conflict_toggle = Some(idx);
                                }
                                if app.mod_graph_conflict_menu == Some(idx) {
                                    conflict_anchor = Some(btn_r);
                                    for (pos, &(mi, ref mname)) in mods.iter().enumerate() {
                                        let kind_label = app
                                            .mod_list
                                            .get(mi)
                                            .map(|m| if is_workshop_mod(m) { "Workshop" } else { "Local" })
                                            .unwrap_or("Local");
                                        if mods.len() == 2 {
                                            if let Some(p) = app.mod_list.get(mi).map(|m| m.path.clone()) {
                                                conflict_menu_items.push((
                                                    format!("Disable \"{mname}\" ({kind_label})"),
                                                    vec![p],
                                                ));
                                            }
                                        } else {
                                            let others: Vec<String> = mods
                                                .iter()
                                                .enumerate()
                                                .filter(|(k, _)| *k != pos)
                                                .filter_map(|(_, &(oi, _))| {
                                                    app.mod_list.get(oi).map(|m| m.path.clone())
                                                })
                                                .collect();
                                            conflict_menu_items.push((
                                                format!("Keep only \"{mname}\" ({kind_label})"),
                                                others,
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                });

            let by = r.bottom() - 48.;
            if let Some((msg, is_warn)) = &app.mod_graph_notice {
                let nr = rect(x + 14., by - 32., box_w - 28., 26.);
                ui.painter().rect_filled(
                    nr,
                    0.,
                    if *is_warn {
                        Color32::from_rgb(0x46, 0x2E, 0x0A)
                    } else {
                        Color32::from_rgb(0x11, 0x3A, 0x29)
                    },
                );
                border(
                    ui,
                    nr,
                    if *is_warn {
                        Color32::from_rgb(0xE0, 0xA8, 0x2E)
                    } else {
                        Color32::from_rgb(0x00, 0xB0, 0x70)
                    },
                );
                text(
                    ui,
                    nr.left() + 10.,
                    nr.center().y,
                    msg,
                    12.5,
                    if *is_warn {
                        Color32::from_rgb(0xFF, 0xD6, 0x85)
                    } else {
                        Color32::from_rgb(0x88, 0xFF, 0xCC)
                    },
                );
            }
            if !app.mod_graph_scanning
                && button(ui, rect(x + 14., by, 116., 34.), "Rescan PBOs", false)
            {
                rescan = true;
            }
            let mut cursor_x = x + 140.;
            let order_count = app.mod_graph_report.load_order_count();
            let collision_count = app.mod_graph_report.collision_count();
            if !app.mod_graph_scanning && order_count > 0 {
                if button(ui, rect(cursor_x, by, 132., 34.), "Fix All Order", true) {
                    fix_all = true;
                }
                cursor_x += 142.;
            }
            if !app.mod_graph_scanning && collision_count > 0 {
                let res_r = rect(cursor_x, by, 160., 34.);
                resolve_anchor = Some(res_r);
                if button(ui, res_r, "Resolve Conflicts…", order_count == 0) {
                    resolve_toggle = true;
                }
            }
            if !app.mod_graph_scanning
                && app.mod_graph_undo.is_some()
                && button(ui, rect(r.right() - 188., by, 72., 34.), "Undo", false)
            {
                do_undo = true;
            }
            if button(ui, rect(r.right() - 108., by, 94., 34.), "Close", false)
                || (!any_popup_open && ui.input(|i| i.key_pressed(egui::Key::Escape)))
            {
                close = true;
            }
        });

    if let Some(idx) = conflict_toggle {
        app.mod_graph_conflict_menu = if app.mod_graph_conflict_menu == Some(idx) {
            None
        } else {
            Some(idx)
        };
        app.mod_graph_resolve_menu = false;
    }
    if resolve_toggle {
        app.mod_graph_resolve_menu = !app.mod_graph_resolve_menu;
        app.mod_graph_conflict_menu = None;
    }

    if let (Some(anchor), false) = (conflict_anchor, conflict_menu_items.is_empty()) {
        let row_h = 30.0_f32;
        let max_len = conflict_menu_items
            .iter()
            .map(|(l, _)| l.len())
            .max()
            .unwrap_or(20);
        let pop_w = (max_len as f32 * 7.2 + 28.).clamp(240., 460.);
        let pop_h = conflict_menu_items.len() as f32 * row_h + 2.;
        let px = (anchor.right() - pop_w).clamp(screen.left() + 8., (screen.right() - pop_w - 8.).max(screen.left() + 8.));
        let py = if anchor.bottom() + 2. + pop_h <= screen.bottom() - 8. {
            anchor.bottom() + 2.
        } else {
            (anchor.top() - 2. - pop_h).max(screen.top() + 8.)
        };
        let pop_r = rect(px, py, pop_w, pop_h);
        let mut clicked_paths: Option<Vec<String>> = None;
        egui::Area::new(egui::Id::new("mg-conflict-popup"))
            .fixed_pos(pop_r.min)
            .movable(false)
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                let (box_r, _) = ui.allocate_exact_size(pop_r.size(), Sense::hover());
                ui.painter().rect_filled(box_r, 0., BLACK);
                for (k, (label, paths)) in conflict_menu_items.iter().enumerate() {
                    let ir = rect(box_r.left() + 1., box_r.top() + 1. + k as f32 * row_h, box_r.width() - 2., row_h);
                    let resp = hit(ui, ir, ("mg-cp-item", k));
                    if resp.hovered() {
                        ui.painter().rect_filled(ir, 0., LINE);
                    }
                    ui.painter()
                        .with_clip_rect(ir.shrink2(vec2(6., 0.)))
                        .display_text(
                            pos2(ir.left() + 10., ir.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(13.),
                            TEXT,
                        );
                    if resp.clicked() {
                        clicked_paths = Some(paths.clone());
                    }
                }
                border(ui, box_r, Color32::from_rgb(0xE0, 0xA8, 0x2E));
            });
        if let Some(paths) = clicked_paths {
            disable_paths = paths;
            app.mod_graph_conflict_menu = None;
        } else if ctx.input(|i| {
            i.key_pressed(egui::Key::Escape)
                || (i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !pop_r.contains(p) && !anchor.contains(p)))
        }) {
            app.mod_graph_conflict_menu = None;
        }
    }

    if app.mod_graph_resolve_menu {
        if let Some(anchor) = resolve_anchor {
            let mut items: Vec<(&str, ConflictStrategy)> = Vec::new();
            if has_mixed_collision {
                items.push(("Keep Workshop, disable Local duplicates", ConflictStrategy::KeepWorkshop));
                items.push(("Keep Local, disable Workshop duplicates", ConflictStrategy::KeepLocal));
            }
            items.push(("Keep earlier in load order, disable duplicates", ConflictStrategy::KeepEarlier));
            let row_h = 32.0_f32;
            let pop_w = 320.0_f32;
            let pop_h = items.len() as f32 * row_h + 2.;
            let px = anchor.left().clamp(screen.left() + 8., (screen.right() - pop_w - 8.).max(screen.left() + 8.));
            let py = (anchor.top() - 4. - pop_h).max(screen.top() + 8.);
            let pop_r = rect(px, py, pop_w, pop_h);
            let mut picked: Option<ConflictStrategy> = None;
            egui::Area::new(egui::Id::new("mg-resolve-popup"))
                .fixed_pos(pop_r.min)
                .movable(false)
                .order(egui::Order::Tooltip)
                .show(ctx, |ui| {
                    let (box_r, _) = ui.allocate_exact_size(pop_r.size(), Sense::hover());
                    ui.painter().rect_filled(box_r, 0., BLACK);
                    for (k, (label, strat)) in items.iter().enumerate() {
                        let ir = rect(box_r.left() + 1., box_r.top() + 1. + k as f32 * row_h, box_r.width() - 2., row_h);
                        let resp = hit(ui, ir, ("mg-res-item", k));
                        if resp.hovered() {
                            ui.painter().rect_filled(ir, 0., LINE);
                        }
                        text(ui, ir.left() + 12., ir.center().y, *label, 13., TEXT);
                        if resp.clicked() {
                            picked = Some(*strat);
                        }
                    }
                    border(ui, box_r, Color32::from_rgb(0xE0, 0xA8, 0x2E));
                });
            if let Some(strat) = picked {
                resolve_strategy = Some(strat);
                app.mod_graph_resolve_menu = false;
            } else if ctx.input(|i| {
                i.key_pressed(egui::Key::Escape)
                    || (i.pointer.any_pressed()
                        && i.pointer
                            .interact_pos()
                            .is_some_and(|p| !pop_r.contains(p) && !anchor.contains(p)))
            }) {
                app.mod_graph_resolve_menu = false;
            }
        }
    }

    fn scan_inputs(mod_list: &[ModEntry]) -> Vec<crate::mod_graph::ModScanInput> {
        mod_list
            .iter()
            .map(|m| crate::mod_graph::ModScanInput {
                path: m.path.clone(),
                display: m.display.clone(),
                enabled: m.enabled,
            })
            .collect()
    }
    fn snapshot_mods(mod_list: &[ModEntry]) -> Vec<(String, bool)> {
        mod_list
            .iter()
            .map(|m| (m.path.clone(), m.enabled))
            .collect()
    }
    fn apply_order_vec(mod_list: &mut Vec<ModEntry>, new_order: Vec<usize>) {
        let old = std::mem::take(mod_list);
        let mut slots: Vec<Option<ModEntry>> = old.into_iter().map(Some).collect();
        *mod_list = new_order
            .into_iter()
            .filter_map(|i| slots.get_mut(i).and_then(Option::take))
            .collect();
    }
    fn auto_reorder_if_safe(app: &mut LauncherApp) -> usize {
        app.recompute_mod_graph();
        if app.mod_graph_report.load_order_count() == 0 {
            return 0;
        }
        let inputs = scan_inputs(&app.mod_list);
        let new_order =
            crate::mod_graph::compute_reordered_indices(inputs.len(), &app.mod_graph_report);
        if let Some((before, after)) = crate::mod_graph::is_safe_order_improvement(
            &inputs,
            &new_order,
            &app.mod_graph_cache,
        ) {
            apply_order_vec(&mut app.mod_list, new_order);
            app.recompute_mod_graph();
            return before - after;
        }
        0
    }
    fn summarize_remaining(report: &crate::mod_graph::ModGraphReport) -> (String, bool) {
        let rem_col = report.collision_count();
        let rem_ord = report.load_order_count();
        let rem_miss = report.missing_count();
        if rem_col == 0 && rem_ord == 0 && rem_miss == 0 {
            return ("All clear.".into(), false);
        }
        let mut parts = Vec::new();
        if rem_col > 0 {
            parts.push(format!("{rem_col} duplicate conflict(s)"));
        }
        if rem_ord > 0 {
            parts.push(format!("{rem_ord} order issue(s)"));
        }
        if rem_miss > 0 {
            parts.push(format!("{rem_miss} missing dependency(ies)"));
        }
        let hint = if rem_col > 0 {
            " — use Resolve Conflicts."
        } else {
            "."
        };
        (format!("{} remain{hint}", parts.join(", ")), true)
    }

    if let Some(strat) = resolve_strategy {
        if !app.mod_graph_scanning {
            app.recompute_mod_graph();
            let inputs = scan_inputs(&app.mod_list);
            let is_ws: Vec<bool> = app.mod_list.iter().map(is_workshop_mod).collect();
            let idxs = crate::mod_graph::compute_conflict_disables(
                &inputs,
                &is_ws,
                &app.mod_graph_report,
                strat,
            );
            disable_paths = idxs
                .into_iter()
                .filter_map(|i| app.mod_list.get(i).map(|m| m.path.clone()))
                .collect();
        }
    }

    if !disable_paths.is_empty() && !app.mod_graph_scanning {
        app.mod_graph_undo = Some(snapshot_mods(&app.mod_list));
        let mut disabled_count = 0usize;
        for m in &mut app.mod_list {
            if m.enabled
                && disable_paths
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(&m.path))
            {
                m.enabled = false;
                disabled_count += 1;
            }
        }
        let order_fixed = auto_reorder_if_safe(app);
        app.save_session();
        let (rem_txt, is_warn) = summarize_remaining(&app.mod_graph_report);
        let msg = if order_fixed > 0 {
            format!("Disabled {disabled_count} conflicting mod(s) and fixed {order_fixed} order issue(s). {rem_txt}")
        } else {
            format!("Disabled {disabled_count} conflicting mod(s). {rem_txt}")
        };
        app.mod_graph_notice = Some((msg, is_warn));
    }

    if rescan && !app.mod_graph_scanning {
        app.mod_graph_cache = crate::mod_graph::ModGraphCache::default();
        app.mod_graph_report = crate::mod_graph::ModGraphReport::default();
        app.mod_graph_notice = None;
        app.mod_graph_conflict_menu = None;
        app.mod_graph_resolve_menu = false;
        app.trigger_mod_graph_scan();
    }
    if let Some(target_path) = enable_path {
        if !app.mod_graph_scanning {
            if let Some(pos) = app
                .mod_list
                .iter()
                .position(|m| m.path.eq_ignore_ascii_case(&target_path))
            {
                app.mod_graph_undo = Some(snapshot_mods(&app.mod_list));
                let display = app.mod_list[pos].display.clone();
                app.mod_list[pos].enabled = true;
                let order_fixed = auto_reorder_if_safe(app);
                let (rem_txt, _) = summarize_remaining(&app.mod_graph_report);
                let is_warn = !app.mod_graph_report.issues.is_empty();
                app.mod_graph_notice = Some((
                    if order_fixed > 0 {
                        format!("Enabled \"{display}\" and updated load order. {rem_txt}")
                    } else {
                        format!("Enabled \"{display}\". {rem_txt}")
                    },
                    is_warn,
                ));
                app.save_session();
            }
        }
    }
    if let Some((dep_path, user_path)) = fix_single {
        if !app.mod_graph_scanning {
            app.recompute_mod_graph();
            let dep_idx = app
                .mod_list
                .iter()
                .position(|m| m.path.eq_ignore_ascii_case(&dep_path));
            let user_idx = app
                .mod_list
                .iter()
                .position(|m| m.path.eq_ignore_ascii_case(&user_path));
            if let (Some(dep_idx), Some(user_idx)) = (dep_idx, user_idx) {
                let inputs = scan_inputs(&app.mod_list);
                let new_order = crate::mod_graph::compute_single_order_fix(
                    inputs.len(),
                    &app.mod_graph_report,
                    dep_idx,
                    user_idx,
                );
                if let Some((before, after)) = crate::mod_graph::is_safe_order_improvement(
                    &inputs,
                    &new_order,
                    &app.mod_graph_cache,
                ) {
                    app.mod_graph_undo = Some(snapshot_mods(&app.mod_list));
                    apply_order_vec(&mut app.mod_list, new_order);
                    app.recompute_mod_graph();
                    app.save_session();
                    let (rem_txt, is_warn) = summarize_remaining(&app.mod_graph_report);
                    app.mod_graph_notice = Some((
                        format!("Fixed {} load-order issue(s). {rem_txt}", before - after),
                        is_warn,
                    ));
                } else {
                    app.mod_graph_notice = Some((
                        "Cannot auto-reorder this pair due to a circular dependency.".into(),
                        true,
                    ));
                }
            }
        }
    }
    if fix_all && !app.mod_graph_scanning {
        app.recompute_mod_graph();
        let inputs = scan_inputs(&app.mod_list);
        let new_order =
            crate::mod_graph::compute_reordered_indices(inputs.len(), &app.mod_graph_report);
        if let Some((before, after)) = crate::mod_graph::is_safe_order_improvement(
            &inputs,
            &new_order,
            &app.mod_graph_cache,
        ) {
            app.mod_graph_undo = Some(snapshot_mods(&app.mod_list));
            apply_order_vec(&mut app.mod_list, new_order);
            app.recompute_mod_graph();
            app.save_session();
            app.mod_graph_notice = Some(if after == 0 {
                let rem_col = app.mod_graph_report.collision_count();
                let rem_miss = app.mod_graph_report.missing_count();
                if rem_col == 0 && rem_miss == 0 {
                    (format!("Fixed all {before} load-order issue(s). All clear."), false)
                } else if rem_col > 0 && rem_miss > 0 {
                    (
                        format!(
                            "Fixed all {before} load-order issue(s). {rem_col} duplicate conflict(s) and {rem_miss} missing dependency(ies) remain — use Resolve Conflicts."
                        ),
                        true,
                    )
                } else if rem_col > 0 {
                    (
                        format!(
                            "Fixed all {before} load-order issue(s). {rem_col} duplicate conflict(s) remain — use Resolve Conflicts."
                        ),
                        true,
                    )
                } else {
                    (
                        format!(
                            "Fixed all {before} load-order issue(s). {rem_miss} missing dependency(ies) remain."
                        ),
                        true,
                    )
                }
            } else {
                (
                    format!(
                        "Fixed {} load-order issue(s); {after} circular dependency(ies) cannot be auto-ordered.",
                        before - after
                    ),
                    true,
                )
            });
        } else {
            app.mod_graph_notice = Some((
                "Remaining load-order issue(s) form a circular dependency and cannot be auto-ordered."
                    .into(),
                true,
            ));
        }
    }
    if do_undo && !app.mod_graph_scanning {
        if let Some(snap) = app.mod_graph_undo.take() {
            let mut pool: Vec<ModEntry> = std::mem::take(&mut app.mod_list);
            let mut restored = Vec::with_capacity(pool.len());
            for (path, enabled) in snap {
                if let Some(pos) = pool.iter().position(|m| m.path.eq_ignore_ascii_case(&path)) {
                    let mut entry = pool.remove(pos);
                    entry.enabled = enabled;
                    restored.push(entry);
                }
            }
            restored.extend(pool);
            app.mod_list = restored;
            app.recompute_mod_graph();
            app.save_session();
            app.mod_graph_conflict_menu = None;
            app.mod_graph_resolve_menu = false;
            app.mod_graph_notice = Some((
                "Restored previous mod order and selection.".into(),
                false,
            ));
        }
    }
    if close {
        app.mod_graph_open = false;
        app.mod_graph_notice = None;
        app.mod_graph_conflict_menu = None;
        app.mod_graph_resolve_menu = false;
        app.mod_graph_undo = None;
    }
}

fn disk_cleaner_modal(ctx: &egui::Context, app: &mut LauncherApp) {
    use crate::cleaner::CleanupKind;
    let screen = ctx.screen_rect();
    let mut close = false;
    let mut rescan = false;
    let mut execute_action: Option<super::CleanerAction> = None;

    egui::Area::new(egui::Id::new("disk-cleaner-modal"))
        .fixed_pos(screen.min)
        .movable(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (bg, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            shade(ui, bg, 185);
            let box_w = 780.0_f32.min((screen.width() - 40.).max(420.));
            let box_h = 500.0_f32.min((screen.height() - 60.).max(320.));
            let r = Rect::from_center_size(screen.center(), vec2(box_w, box_h));
            let x = r.left();
            let y = r.top();
            ui.painter().rect_filled(r, 0., Color32::from_gray(17));
            border(ui, r, LINE);
            ui.painter()
                .rect_filled(rect(x, y, box_w, 40.), 0., Color32::from_gray(28));
            text(ui, x + 16., y + 20., "Workshop Disk Cleaner", 16., WHITE);
            let summary = if app.cleaner_scanning {
                "Scanning Steam Workshop folders…".to_owned()
            } else if let Some(rep) = &app.cleaner_report {
                format!(
                    "Total: {} · Leftover: {} · Unused: {}",
                    super::downloads::format_bytes(rep.total_bytes),
                    super::downloads::format_bytes(rep.leftover_bytes),
                    super::downloads::format_bytes(rep.unused_bytes),
                )
            } else {
                String::new()
            };
            ui.painter().display_text(
                pos2(r.right() - 44., y + 20.),
                Align2::RIGHT_CENTER,
                &summary,
                FontId::proportional(12.5),
                MUTED,
            );
            if hit(ui, rect(r.right() - 36., y, 36., 40.), "dc-close").clicked() {
                close = true;
            }
            for dir in [-1., 1.] {
                let c = pos2(r.right() - 18., y + 20.);
                ui.painter().line_segment(
                    [c + vec2(-5., -5. * dir), c + vec2(5., 5. * dir)],
                    Stroke::new(2.0_f32, WHITE),
                );
            }

            // Quick selection toolbar.
            if button(ui, rect(x + 14., y + 48., 122., 26.), "Select Leftover", false) {
                if let Some(rep) = &app.cleaner_report {
                    for it in &rep.items {
                        if it.kind == CleanupKind::LeftoverFolder {
                            app.cleaner_selected.insert(it.id);
                        }
                    }
                }
            }
            if button(ui, rect(x + 144., y + 48., 122., 26.), "Select Unused", false) {
                if let Some(rep) = &app.cleaner_report {
                    for it in &rep.items {
                        if it.kind == CleanupKind::UnusedSubscription {
                            app.cleaner_selected.insert(it.id);
                        }
                    }
                }
            }
            if button(ui, rect(x + 274., y + 48., 74., 26.), "Clear", false) {
                app.cleaner_selected.clear();
            }
            if button(ui, rect(x + 356., y + 48., 84., 26.), "Rescan", false) {
                rescan = true;
            }
            if let Some(notice) = &app.cleaner_notice {
                ui.painter().display_text(
                    pos2(r.right() - 16., y + 61.),
                    Align2::RIGHT_CENTER,
                    notice,
                    FontId::proportional(12.5),
                    Color32::from_rgb(0x88, 0xFF, 0xCC),
                );
            }

            let list_r = rect(x + 14., y + 84., box_w - 28., box_h - 156.);
            ui.painter().rect_filled(list_r, 0., Color32::from_gray(11));
            border(ui, list_r, LINE);
            let mut inner = ui.child_ui_with_id_source(
                list_r.shrink(6.),
                egui::Layout::top_down(egui::Align::Min),
                "dc-scroll",
            );
            egui::ScrollArea::vertical()
                .id_source("dc-items-list")
                .auto_shrink([false, false])
                .show(&mut inner, |ui| {
                    let Some(rep) = app.cleaner_report.as_ref() else {
                        ui.add_space(20.);
                        ui.label(
                            egui::RichText::new("Scanning Workshop folders…")
                                .color(MUTED)
                                .size(14.),
                        );
                        return;
                    };
                    if rep.items.is_empty() {
                        ui.add_space(20.);
                        ui.label(
                            egui::RichText::new("No Steam Workshop mod folders found.")
                                .color(MUTED)
                                .size(14.),
                        );
                        return;
                    }
                    for item in &rep.items {
                        let (row_r, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
                        if !ui.is_rect_visible(row_r) {
                            continue;
                        }
                        ui.painter().rect_filled(
                            row_r.shrink2(vec2(0., 1.)),
                            0.,
                            Color32::from_gray(20),
                        );
                        let selectable = item.kind != CleanupKind::InUse;
                        if selectable {
                            let mut checked = app.cleaner_selected.contains(&item.id);
                            if check(
                                ui,
                                row_r.left() + 8.,
                                row_r.center().y,
                                "",
                                &mut checked,
                                ("dc-sel", item.id),
                            ) {
                                if checked {
                                    app.cleaner_selected.insert(item.id);
                                } else {
                                    app.cleaner_selected.remove(&item.id);
                                }
                            }
                        }
                        ui.painter()
                            .with_clip_rect(rect(
                                row_r.left() + 34.,
                                row_r.top(),
                                (row_r.width() - 290.).max(80.),
                                row_r.height(),
                            ))
                            .display_text(
                                pos2(row_r.left() + 36., row_r.center().y - 6.),
                                Align2::LEFT_CENTER,
                                &item.name,
                                FontId::proportional(13.5),
                                if selectable { WHITE } else { MUTED },
                            );
                        text(
                            ui,
                            row_r.left() + 36.,
                            row_r.center().y + 9.,
                            &item.reason,
                            11.,
                            MUTED,
                        );
                        let (pill_txt, pill_col) = match item.kind {
                            CleanupKind::LeftoverFolder => ("Leftover", RED_HOVER),
                            CleanupKind::UnusedSubscription => {
                                ("Unused", Color32::from_rgb(0xE0, 0xA8, 0x2E))
                            }
                            CleanupKind::InUse => ("In use", Color32::from_rgb(0x00, 0xD0, 0x84)),
                        };
                        let pill = rect(row_r.right() - 186., row_r.center().y - 10., 76., 20.);
                        ui.painter().rect_filled(pill, 3., Color32::from_gray(30));
                        border(ui, pill, pill_col);
                        ui.painter().display_text(
                            pill.center() - vec2(0., 0.5),
                            Align2::CENTER_CENTER,
                            pill_txt,
                            FontId::proportional(11.5),
                            pill_col,
                        );
                        ui.painter().display_text(
                            pos2(row_r.right() - 10., row_r.center().y),
                            Align2::RIGHT_CENTER,
                            super::downloads::format_bytes(item.size_bytes),
                            FontId::proportional(13.),
                            WHITE,
                        );
                    }
                });

            let by = r.bottom() - 56.;
            if let Some(confirm) = app.cleaner_confirm.clone() {
                let (prompt, ok_label, is_red) = match &confirm {
                    super::CleanerAction::DeleteLeftover(ids) => {
                        let bytes: u64 = app
                            .cleaner_report
                            .as_ref()
                            .map(|rep| {
                                rep.items
                                    .iter()
                                    .filter(|i| ids.contains(&i.id))
                                    .map(|i| i.size_bytes)
                                    .sum()
                            })
                            .unwrap_or(0);
                        (
                            format!(
                                "Permanently delete {} leftover folders ({})? Cannot be undone.",
                                ids.len(),
                                super::downloads::format_bytes(bytes)
                            ),
                            "Confirm Delete",
                            true,
                        )
                    }
                    super::CleanerAction::Unsubscribe(ids) => {
                        let bytes: u64 = app
                            .cleaner_report
                            .as_ref()
                            .map(|rep| {
                                rep.items
                                    .iter()
                                    .filter(|i| ids.contains(&i.id))
                                    .map(|i| i.size_bytes)
                                    .sum()
                            })
                            .unwrap_or(0);
                        (
                            format!(
                                "Unsubscribe from {} unused mods ({}) in Steam?",
                                ids.len(),
                                super::downloads::format_bytes(bytes)
                            ),
                            "Confirm Unsubscribe",
                            true,
                        )
                    }
                };
                text(ui, x + 16., by + 18., prompt, 13., Color32::from_rgb(0xFF, 0xD2, 0x6A));
                if button(ui, rect(r.right() - 266., by + 2., 152., 34.), ok_label, is_red) {
                    execute_action = Some(confirm);
                }
                if button(ui, rect(r.right() - 104., by + 2., 90., 34.), "Cancel", false) {
                    app.cleaner_confirm = None;
                }
            } else {
                let (mut sel_leftover, mut sel_left_b) = (Vec::new(), 0u64);
                let (mut sel_unused, mut sel_unused_b) = (Vec::new(), 0u64);
                if let Some(rep) = &app.cleaner_report {
                    for it in &rep.items {
                        if !app.cleaner_selected.contains(&it.id) {
                            continue;
                        }
                        match it.kind {
                            CleanupKind::LeftoverFolder => {
                                sel_leftover.push(it.id);
                                sel_left_b = sel_left_b.saturating_add(it.size_bytes);
                            }
                            CleanupKind::UnusedSubscription => {
                                sel_unused.push(it.id);
                                sel_unused_b = sel_unused_b.saturating_add(it.size_bytes);
                            }
                            CleanupKind::InUse => {}
                        }
                    }
                }
                if !sel_leftover.is_empty() && !app.cleaner_busy {
                    let lbl = format!(
                        "Delete Leftover ({})",
                        super::downloads::format_bytes(sel_left_b)
                    );
                    if button(ui, rect(x + 14., by + 2., 210., 34.), &lbl, true) {
                        app.cleaner_confirm = Some(super::CleanerAction::DeleteLeftover(sel_leftover));
                    }
                }
                if !sel_unused.is_empty() && !app.cleaner_busy {
                    let bx = if sel_left_b > 0 { x + 234. } else { x + 14. };
                    let lbl = format!(
                        "Unsubscribe ({})",
                        super::downloads::format_bytes(sel_unused_b)
                    );
                    if button(ui, rect(bx, by + 2., 200., 34.), &lbl, false) {
                        app.cleaner_confirm = Some(super::CleanerAction::Unsubscribe(sel_unused));
                    }
                }
                if app.cleaner_report.as_ref().is_some_and(|r| !r.subscriptions_known) {
                    text(
                        ui,
                        x + 14.,
                        by + 42.,
                        "Steam offline — leftover detection requires Steam connection.",
                        11.5,
                        MUTED,
                    );
                }
                if button(ui, rect(r.right() - 104., by + 2., 90., 34.), "Close", false)
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    close = true;
                }
            }
        });

    if rescan {
        app.start_disk_cleaner_scan();
    }
    if let Some(action) = execute_action {
        match action {
            super::CleanerAction::DeleteLeftover(ids) => {
                if let Some(ws) = app
                    .cleaner_report
                    .as_ref()
                    .and_then(|r| r.workshop_root.clone())
                {
                    if let Some(subs) = app.steam.subscriptions() {
                        let game = app.paths.game_dir.clone();
                        let tx = app.tx.clone();
                        let ctx = ctx.clone();
                        app.cleaner_busy = true;
                        std::thread::Builder::new()
                            .name("workshop-delete".into())
                            .spawn(move || {
                                let (deleted, reclaimed_bytes, errors) =
                                    crate::cleaner::delete_leftover_folders(&ws, &game, &ids, &subs);
                                let _ = tx.send(super::GuiEvent::DiskCleaned {
                                    deleted,
                                    reclaimed_bytes,
                                    errors,
                                });
                                ctx.request_repaint();
                            })
                            .ok();
                    } else {
                        app.fail("Cannot delete leftover folders while Steam subscriptions are unavailable.");
                        app.cleaner_confirm = None;
                    }
                }
            }
            super::CleanerAction::Unsubscribe(ids) => {
                let count = ids.len();
                match app.steam.subscribe(ids, app.tx.clone(), true) {
                    Ok(()) => {
                        app.cleaner_confirm = None;
                        app.cleaner_selected.clear();
                        app.cleaner_notice = Some(format!(
                            "Requested Steam unsubscribe for {count} mods."
                        ));
                    }
                    Err(e) => {
                        app.fail(e);
                        app.cleaner_confirm = None;
                    }
                }
            }
        }
    }
    if close {
        app.cleaner_open = false;
        app.cleaner_confirm = None;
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
fn read_meta_name(folder: &str) -> Option<String> {
    std::fs::read_to_string(Path::new(folder).join("meta.cpp"))
        .ok()
        .and_then(|s| {
            s.lines().find_map(|line| {
                line.trim()
                    .strip_prefix("name")
                    .and_then(|line| line.split('"').nth(1))
                    .map(str::to_owned)
            })
        })
}
fn workshop_entry(id: u64, folder: String) -> ModEntry {
    let name = read_meta_name(&folder).unwrap_or_else(|| format!("Workshop {id}"));
    entry(folder, name, Some(id))
}
pub(super) fn merge_steam_workshop(app: &mut LauncherApp) {
    let Some(client) = app.steam.client.as_ref() else {
        return;
    };
    let ugc = client.ugc();
    let subscribed = ugc.subscribed_items(false);
    let mut by_id: std::collections::HashMap<u64, usize> = app
        .mod_list
        .iter()
        .enumerate()
        .filter_map(|(i, m)| Some((m.steam_id?, i)))
        .collect();
    let mut changed = false;
    for file_id in subscribed {
        let state = ugc.item_state(file_id);
        if !state.contains(steamworks::ItemState::INSTALLED) {
            continue;
        }
        let Some(info) = ugc.item_install_info(file_id) else {
            continue;
        };
        if !Path::new(&info.folder).join("addons").is_dir() {
            continue;
        }
        if let Some(&idx) = by_id.get(&file_id.0) {
            let m = &mut app.mod_list[idx];
            if m.path.starts_with("steam:") {
                if m.display.starts_with("Workshop ") {
                    if let Some(name) = read_meta_name(&info.folder) {
                        m.display = name;
                    }
                }
                m.signatures_present = has_signatures(Path::new(&info.folder));
                m.path = info.folder;
                changed = true;
            }
        } else {
            let mut m = workshop_entry(file_id.0, info.folder);
            m.signatures_present = has_signatures(Path::new(&m.path));
            let idx = app.mod_list.len();
            app.mod_list.push(m);
            by_id.insert(file_id.0, idx);
            changed = true;
        }
    }
    if changed {
        app.sync_mod_graph(true);
    }
}
pub(super) fn register_local_mod(app: &mut LauncherApp, dir: &Path) -> Option<String> {
    if !dir.is_absolute() || !dir.is_dir() || !is_local_mod_dir(dir) {
        return None;
    }
    let stored = clean_local_path(&dir.display().to_string());
    if stored.contains([';', '"', '\0', '\n', '\r']) {
        return None;
    }
    if let Some(existing) = app.mod_list.iter().find(|m| matches_path(m, &stored)) {
        return Some(existing.path.clone());
    }
    let name = dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .trim_start_matches('@')
        .to_owned();
    if !app
        .session
        .local
        .iter()
        .any(|p| norm_path_key(p) == norm_path_key(&stored))
    {
        app.session.local.push(stored.clone());
    }
    let mut local = entry(stored.clone(), name, None);
    local.local_name = read_meta_name(&stored);
    local.signatures_present = has_signatures(dir);
    app.mod_list.push(local);
    app.recompute_mod_graph();
    app.trigger_mod_graph_scan();
    app.save_session();
    Some(stored)
}

pub(super) fn add_local_paths(mods: &mut Vec<ModEntry>, paths: &[String]) {
    for path in paths {
        let cleaned = clean_local_path(path);
        let p = Path::new(&cleaned);
        if p.is_absolute() && p.is_dir() && !mods.iter().any(|m| matches_path(m, &cleaned)) {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .trim_start_matches('@')
                .to_owned();
            let mut m = entry(cleaned.clone(), name, None);
            m.local_name = read_meta_name(&cleaned);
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
            by_path.entry(norm_path_key(p)).or_insert(i);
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
            AddonId::Local(path) => by_path.get(&norm_path_key(path)),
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
    mods: &mut Vec<ModEntry>,
    folders: &std::collections::HashMap<u64, String>,
) {
    let mut by_id: std::collections::HashMap<u64, usize> = mods
        .iter()
        .enumerate()
        .filter_map(|(i, m)| Some((m.steam_id?, i)))
        .collect();
    for (&id, folder) in folders {
        if let Some(&idx) = by_id.get(&id) {
            let m = &mut mods[idx];
            if m.path.starts_with("steam:") || m.display == format!("Workshop {id}") {
                m.display = read_meta_name(folder).unwrap_or_else(|| format!("Workshop {id}"));
            }
            if m.path != *folder {
                m.signatures_present = has_signatures(Path::new(folder));
                m.aliases
                    .push(std::mem::replace(&mut m.path, folder.clone()));
            }
        } else {
            let mut m = workshop_entry(id, folder.clone());
            m.signatures_present = has_signatures(Path::new(folder));
            let idx = mods.len();
            mods.push(m);
            by_id.insert(id, idx);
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
    app.sync_mod_graph(true);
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
    #[test]
    fn select_ids_matches_local_preset_with_trailing_backslash_and_case_diff() {
        let mut mods = vec![entry(r"P:\!Mods\@Test".into(), "Test".into(), None)];
        let missing = select_ids(&mut mods, &[r"local:P:\!MODS\@TEST\".into()]);
        assert!(missing.is_empty());
        assert_eq!(mods.len(), 1);
        assert!(mods[0].enabled);
        assert_eq!(mods[0].path, r"P:\!Mods\@Test");
    }
    #[test]
    fn apply_downloads_inserts_new_workshop_mods_without_enabling_them() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "dayz-rs-apply-dl-{}-{nanos}",
            std::process::id()
        ));
        let mod_new = dir.join("3560310973");
        std::fs::create_dir_all(mod_new.join("addons")).unwrap();
        std::fs::write(mod_new.join("meta.cpp"), r#"name = "TraderX";"#).unwrap();
        let mod_upd = dir.join("2441462118");
        std::fs::create_dir_all(mod_upd.join("addons")).unwrap();
        std::fs::write(mod_upd.join("meta.cpp"), r#"name = "Fish Knife";"#).unwrap();

        let mut mods = vec![entry(
            "steam:2441462118".into(),
            "Workshop 2441462118 · download required".into(),
            Some(2441462118),
        )];
        mods[0].enabled = true;
        let folders = std::collections::HashMap::from([
            (3560310973, mod_new.display().to_string()),
            (2441462118, mod_upd.display().to_string()),
        ]);
        apply_downloads(&mut mods, &folders);

        assert_eq!(mods.len(), 2);
        assert_eq!(mods[0].display, "Fish Knife");
        assert_eq!(mods[0].path, mod_upd.display().to_string());
        assert!(mods[0].enabled);

        let inserted = mods.iter().find(|m| m.steam_id == Some(3560310973)).unwrap();
        assert_eq!(inserted.display, "TraderX");
        assert_eq!(inserted.path, mod_new.display().to_string());
        assert!(!inserted.enabled);

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "Read-only audit of all locally installed mod folders and presets"]
    fn real_all_mod_folders_resolve_cleanly() {
        let game_dir = crate::locator::GamePaths::locate().unwrap().game_dir;
        let mods = scan_mods_fast(&game_dir, None);
        assert!(!mods.is_empty(), "No installed mods found");
        for m in &mods {
            let dir = resolve_mod_dir(&game_dir, &m.path, m.steam_id, &m.aliases)
                .unwrap_or_else(|| panic!("Could not resolve folder for {} ({})", m.display, m.path));
            let resolved = crate::winproc::resolve_openable_dir(&dir).unwrap_or_else(|e| {
                panic!("Could not open dir {} for {}: {e}", dir.display(), m.display)
            });
            assert!(resolved.is_dir(), "Not a dir: {}", resolved.display());
            let s = resolved.to_string_lossy();
            assert!(!s.contains('/'), "Forward slash in resolved path: {s}");
            assert!(!s.starts_with(r"\\?\"), "Verbatim prefix in resolved path: {s}");
        }
        let preset_list = presets::load_presets(&presets::presets_folder());
        for pi in &preset_list {
            let mut copy = mods.clone();
            let _ = select_ids(&mut copy, &pi.ids);
            for tok in &pi.ids {
                if let Some(AddonId::Local(lp)) = AddonId::parse(tok) {
                    if Path::new(&clean_local_path(&lp)).is_dir() {
                        assert!(
                            !copy.iter().any(|m| {
                                norm_path_key(&m.path) == norm_path_key(&lp)
                                    && m.display.starts_with("Missing local mod")
                            }),
                            "Preset {} created false Missing local mod for {lp}",
                            pi.name
                        );
                    }
                }
            }
        }
        println!(
            "Resolved {} installed mod folders cleanly; checked {} preset(s).",
            mods.len(),
            preset_list.len()
        );
    }
}
