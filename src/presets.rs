//! Port of Launcher.Presets (FileBasedPresetManager) + AddonIdentifierFactory.
//!
//! Preset file format (.preset2, XML):
//!   <addons-presets>
//!     <last-update>2026-08-23T23:19:08.1898458-04:00</last-update>
//!     <published-ids>
//!       <id>steam:2628707698</id>
//!       <id>local:C:\some\path</id>
//!     </published-ids>
//!   </addons-presets>
//!
//! Location: %LOCALAPPDATA%\DayZ Launcher\Presets\  (default file: dayz.defaultpreset2)
//! Id tokens: "steam:<publishId>" | "local:<path>" (prefix split on first ':', case-insensitive)

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct PresetInfo {
    pub name: String,
    pub last_update: String,
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddonId {
    Steam(u64),
    Local(String),
}

impl AddonId {
    /// AddonIdentifierFactory.Create: split on first ':', prefix case-insensitive.
    pub fn parse(token: &str) -> Option<Self> {
        let (prefix, data) = token.split_once(':')?;
        match prefix.to_ascii_lowercase().as_str() {
            "steam" => data.parse().ok().map(AddonId::Steam),
            "local" => Some(AddonId::Local(data.to_string())),
            _ => None,
        }
    }
    pub fn to_token(&self) -> String {
        match self {
            AddonId::Steam(id) => format!("steam:{id}"),
            AddonId::Local(p) => format!("local:{p}"),
        }
    }
}

pub fn presets_folder() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    local.join("DayZ Launcher").join("Presets")
}

fn preset_path(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.preset2"))
}

pub fn default_preset_path(folder: &Path) -> PathBuf {
    folder.join("dayz.defaultpreset2")
}

/// Minimal XML extraction — the format is fixed and simple; no full parser needed.
fn extract_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].to_string())
}

/// Accept one complete list. Never silently skip unparseable entries.
pub fn import_ids(path: &Path) -> anyhow::Result<Vec<String>> {
    use anyhow::ensure;
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("html") || s.eq_ignore_ascii_case("htm"))
    {
        return parse_html_preset(&std::fs::read_to_string(path)?);
    }
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("txt"))
    {
        return parse_workshop_list(&std::fs::read_to_string(path)?);
    }
    if let Some(preset) = load_preset_file(path) {
        ensure!(
            preset.ids.iter().all(|s| match AddonId::parse(s) {
                Some(AddonId::Steam(id)) => id != 0,
                Some(AddonId::Local(path)) => !path.trim().is_empty(),
                None => false,
            }),
            "Invalid preset entry"
        );
        return Ok(preset.ids);
    }
    if let Ok(raw) = std::fs::read_to_string(path) {
        let head = raw.trim_start_matches('\u{feff}').trim_start();
        let lower_head: String = head.chars().take(16).collect::<String>().to_ascii_lowercase();
        if lower_head.starts_with("<!doctype") || lower_head.starts_with("<html") {
            return parse_html_preset(&raw);
        }
    }
    anyhow::bail!("Invalid DayZ preset")
}

fn extract_workshop_ids_from_html_chunk(
    chunk: &str,
    ids: &mut Vec<String>,
    seen: &mut std::collections::HashSet<u64>,
) -> anyhow::Result<()> {
    let lower = chunk.to_ascii_lowercase();
    let needle = "steamcommunity.com/sharedfiles/filedetails/";
    let mut from = 0;
    while let Some(rel) = lower[from..].find(needle) {
        let after = &chunk[from + rel + needle.len()..];
        let after_low = &lower[from + rel + needle.len()..];
        from += rel + needle.len();
        let Some(qpos) = after.find('?') else {
            continue;
        };
        let query = after[qpos + 1..].split(['"', '\'', '<', '>', ' ', '\r', '\n', '\t']).next().unwrap_or("");
        let query_low = after_low[qpos + 1..].split(['"', '\'', '<', '>', ' ', '\r', '\n', '\t']).next().unwrap_or("");
        let mut raw_id = None;
        for (pair, pair_low) in query.split(['&', ';']).zip(query_low.split(['&', ';'])) {
            if pair_low.starts_with("id=") {
                raw_id = Some(&pair[3..]);
                break;
            }
            if pair_low.starts_with("amp;id=") {
                raw_id = Some(&pair[7..]);
                break;
            }
        }
        let Some(raw) = raw_id else {
            continue;
        };
        let digits: String = raw.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            continue;
        }
        let id = digits
            .parse::<u64>()
            .map_err(|_| anyhow::anyhow!("Invalid Workshop ID in HTML preset: {digits}"))?;
        anyhow::ensure!(id != 0, "Invalid Workshop ID 0 in HTML preset");
        if seen.insert(id) {
            ids.push(format!("steam:{id}"));
        }
    }
    Ok(())
}

/// Parses Bohemia's official DayZ/Arma Launcher `.html` preset export in exact
/// order. Prefers `<tr data-type="ModContainer">` rows when present.
pub fn parse_html_preset(input: &str) -> anyhow::Result<Vec<String>> {
    let clean = input.trim_start_matches('\u{feff}');
    let lower = clean.to_ascii_lowercase();
    let mut ids = Vec::new();
    let mut seen = std::collections::HashSet::new();

    if lower.contains("modcontainer") {
        let mut pos = 0;
        while let Some(rel) = lower[pos..].find("<tr") {
            let tag_start = pos + rel;
            let Some(gt_rel) = lower[tag_start..].find('>') else {
                break;
            };
            let tag_end = tag_start + gt_rel + 1;
            let open_tag = &lower[tag_start..tag_end];
            if open_tag.contains("data-type=\"modcontainer\"")
                || open_tag.contains("data-type='modcontainer'")
            {
                let row_end = lower[tag_end..]
                    .find("</tr>")
                    .map(|r| tag_end + r)
                    .unwrap_or(clean.len());
                extract_workshop_ids_from_html_chunk(&clean[tag_end..row_end], &mut ids, &mut seen)?;
                pos = row_end;
            } else {
                pos = tag_end;
            }
        }
    }
    if ids.is_empty() {
        extract_workshop_ids_from_html_chunk(clean, &mut ids, &mut seen)?;
    }
    anyhow::ensure!(!ids.is_empty(), "No Steam Workshop IDs found in HTML preset");
    Ok(ids)
}
fn parse_workshop_list(input: &str) -> anyhow::Result<Vec<String>> {
    use anyhow::{ensure, Context};
    let clean = input.trim_start_matches('\u{feff}');
    if crate::packcode::looks_like_pack_code(clean) {
        let pack = crate::packcode::decode(clean)?;
        return Ok(pack.ids.into_iter().map(|id| format!("steam:{id}")).collect());
    }
    let mut ids = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for token in clean
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|s| !s.is_empty())
    {
        let raw = token
            .strip_prefix("steam:")
            .or_else(|| {
                token
                    .strip_prefix("https://steamcommunity.com/sharedfiles/filedetails/?id=")
                    .map(|s| s.split('&').next().unwrap())
            })
            .unwrap_or(token);
        let id = raw
            .parse::<std::num::NonZeroU64>()
            .with_context(|| format!("Invalid Workshop ID near entry {}", ids.len() + 1))?;
        if seen.insert(id) {
            ids.push(format!("steam:{id}"));
        }
    }
    ensure!(!ids.is_empty(), "Empty Workshop list");
    Ok(ids)
}
pub fn load_preset_file(path: &Path) -> Option<PresetInfo> {
    let xml = std::fs::read_to_string(path).ok()?;
    let name = path.file_stem()?.to_string_lossy().trim().to_string();
    let last_update = extract_tag(&xml, "last-update").unwrap_or_default();
    let mut ids = Vec::new();
    if xml.contains("<published-ids />") || xml.contains("<published-ids/>") {
        return Some(PresetInfo {
            name,
            last_update,
            ids,
        });
    }
    {
        let block = extract_tag(&xml, "published-ids")?;
        // <id>...</id> may repeat; scan manually.
        let mut rest = block.trim();
        while !rest.is_empty() {
            let after = rest.strip_prefix("<id>")?;
            let end = after.find("</id>")?;
            let token = after[..end].trim();
            if token.is_empty() {
                return None;
            }
            {
                let token = token
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&");
                AddonId::parse(&token)?;
                ids.push(token);
            }
            rest = after[end + 5..].trim_start();
        }
    }
    Some(PresetInfo {
        name,
        last_update,
        ids,
    })
}

pub fn load_presets(folder: &Path) -> Vec<PresetInfo> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(folder) {
        Ok(e) => e,
        Err(_) => return out,
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .map(|x| x.eq_ignore_ascii_case("preset2"))
                .unwrap_or(false)
        })
        .collect();
    paths.sort();
    for p in paths {
        if let Some(pi) = load_preset_file(&p) {
            out.push(pi);
        }
    }
    out
}

pub fn create_document(pi: &PresetInfo) -> String {
    let mut s = String::new();
    s.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n");
    s.push_str("<addons-presets>\r\n");
    s.push_str(&format!("  <last-update>{}</last-update>\r\n", iso_now()));
    s.push_str("  <published-ids>\r\n");
    for id in &pi.ids {
        let encoded = id
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        s.push_str(&format!("    <id>{encoded}</id>\r\n"));
    }
    s.push_str("  </published-ids>\r\n");
    s.push_str("</addons-presets>\r\n");
    s
}

fn iso_now() -> String {
    // DateTime.Now round-trip-ish; good enough for the last-update field.
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs();
    let (y, mo, da, h, mi, se) = {
        let days = secs / 86400;
        let tod = secs % 86400;
        // civil from days, Howard Hinnant's algorithm
        let z = days + 719468;
        let era = z / 146097;
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        (
            if m <= 2 { y + 1 } else { y },
            m,
            d,
            tod / 3600,
            (tod % 3600) / 60,
            tod % 60,
        )
    };
    format!("{y:04}-{mo:02}-{da:02}T{h:02}:{mi:02}:{se:02}")
}

pub fn save_preset(folder: &Path, pi: &PresetInfo) -> std::io::Result<()> {
    if pi.name.trim().is_empty() || pi.name.contains(['/', '\\', ':']) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    std::fs::create_dir_all(folder)?;
    std::fs::write(preset_path(folder, &pi.name), create_document(pi))
}

pub fn save_default_preset(folder: &Path, pi: &PresetInfo) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    std::fs::write(default_preset_path(folder), create_document(pi))
}

pub fn rename_preset(folder: &Path, old: &str, new: &str) -> std::io::Result<()> {
    use std::io::ErrorKind;
    if [old, new]
        .iter()
        .any(|n| n.trim().is_empty() || n.contains(['/', '\\', ':']))
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    if old == new {
        return Ok(());
    }
    let dest = preset_path(folder, new);
    if dest.try_exists()? {
        return Err(ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(preset_path(folder, old), dest)
}

pub fn remove_preset(folder: &Path, pi: &PresetInfo) -> std::io::Result<()> {
    std::fs::remove_file(preset_path(folder, &pi.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_preserves_contents_and_rejects_collisions() {
        let dir = std::env::temp_dir().join(format!("dayz-rs-presets-{}", std::process::id()));
        let pi = PresetInfo {
            name: "Example".into(),
            last_update: String::new(),
            ids: vec!["local:C:\\A & B".into(), "steam:123".into()],
        };
        save_preset(&dir, &pi).unwrap();
        rename_preset(&dir, "Example", "Renamed").unwrap();
        assert_eq!(load_presets(&dir)[0].ids, pi.ids);
        save_preset(&dir, &pi).unwrap();
        assert!(rename_preset(&dir, "Example", "Renamed").is_err());
        assert!(rename_preset(&dir, "Example", "../oops").is_err());
        assert_eq!(load_presets(&dir).len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn huge_text_import_is_ordered_and_rejects_partial_input() {
        let mut text = String::from(
            "\u{feff}https://steamcommunity.com/sharedfiles/filedetails/?id=42&x=1;steam:42,",
        );
        for id in 1..=50000 {
            text.push_str(&format!("{id}\r\n"));
        }
        let start = std::time::Instant::now();
        let ids = parse_workshop_list(&text).unwrap();
        println!(
            "Imported {} unique Workshop IDs in {:?}",
            ids.len(),
            start.elapsed()
        );
        assert_eq!(ids.len(), 50000);
        assert_eq!(ids[0], "steam:42");
        assert_eq!(ids.last().unwrap(), "steam:50000");
        for bad in ["1,2,bad,4", "1,0", "", "123;local:bad"] {
            assert!(parse_workshop_list(bad).is_err());
        }
    }
    #[test]
    fn parses_real_preset_token() {
        assert_eq!(
            AddonId::parse("steam:2628707698"),
            Some(AddonId::Steam(2628707698))
        );
        assert_eq!(AddonId::parse("STEAM:123"), Some(AddonId::Steam(123)));
        assert_eq!(
            AddonId::parse("local:C:\\x"),
            Some(AddonId::Local("C:\\x".into()))
        );
        assert!(AddonId::parse("nonsense").is_none());
    }
    #[test]
    fn imports_pack_code_through_workshop_list_parser() {
        let code = crate::packcode::encode(Some("Squad"), &[1559212036, 1565871491]).unwrap();
        let ids = parse_workshop_list(&code).unwrap();
        assert_eq!(ids, vec!["steam:1559212036", "steam:1565871491"]);
    }
    #[test]
    fn parses_official_html_preset_in_exact_order() {
        let html = "\u{feff}<!DOCTYPE html><html><body><table>
            <tr data-type=\"ModContainer\"><td data-type=\"DisplayName\">CF</td><td><a href=\"https://steamcommunity.com/sharedfiles/filedetails/?id=1559212036&amp;searchtext=\" data-type=\"Link\">CF</a></td></tr>
            <tr data-type=\"ModContainer\"><td data-type=\"DisplayName\">Dup</td><td><a href=\"https://steamcommunity.com/sharedfiles/filedetails/?id=1559212036\">CF</a></td></tr>
            <tr data-type=\"ModContainer\"><td data-type=\"DisplayName\">Expansion</td><td><a href=\"http://steamcommunity.com/sharedfiles/filedetails/?id=2116157322&searchtext=exp\">Exp</a></td></tr>
            </table><a href=\"https://steamcommunity.com/sharedfiles/filedetails/?id=999999\">Footer</a></body></html>";
        let ids = parse_html_preset(html).unwrap();
        assert_eq!(ids, vec!["steam:1559212036", "steam:2116157322"]);
        let plain_html = "<a href=\"https://steamcommunity.com/sharedfiles/filedetails/?id=2545327648\">Dabs</a>";
        assert_eq!(parse_html_preset(plain_html).unwrap(), vec!["steam:2545327648"]);
        assert!(parse_html_preset("<html><body>no mods here</body></html>").is_err());
        assert!(parse_html_preset("<a href=\"https://steamcommunity.com/sharedfiles/filedetails/?id=0\">bad</a>").is_err());
    }
}
