//! Read named images from the installed launcher's .NET resource table as data.
//! No assembly is executed and no extracted artwork is written to disk.
use std::{collections::HashMap, path::Path, sync::OnceLock};

type Images = HashMap<String, Vec<u8>>;
static ART: OnceLock<Images> = OnceLock::new();

pub(super) fn load(game: &Path) {
    ART.get_or_init(|| {
        let root = game.join("Launcher");
        let preferred = root.join("en-US/DayZLauncher.resources.dll");
        let languages = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path().join("DayZLauncher.resources.dll"));
        for file in std::iter::once(preferred).chain(languages) {
            if !file.metadata().is_ok_and(|m| m.len() <= 32 << 20) {
                continue;
            }
            if let Ok(bytes) = std::fs::read(file) {
                if let Some(images) = resources(&bytes) {
                    return images;
                }
            }
        }
        tracing::warn!("DayZ launcher artwork unavailable. Using fallback icons.");
        Images::new()
    });
}

pub(super) fn get(name: &str) -> &'static [u8] {
    ART.get()
        .and_then(|images| images.get(name))
        .map_or(&[], Vec::as_slice)
}

fn int(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn resources(dll: &[u8]) -> Option<Images> {
    dll.windows(4)
        .enumerate()
        .filter(|(_, magic)| *magic == [0xce, 0xca, 0xef, 0xbe])
        .find_map(|(i, _)| table(&dll[i..]))
}

// ResourceReader v2 with built-in Stream entries. Offsets are relative to
// the start of this table, the name section or the data section respectively.
fn table(bytes: &[u8]) -> Option<Images> {
    let header = 12 + int(bytes, 8)?;
    if int(bytes, header)? != 2 || int(bytes, header + 8)? != 0 {
        return None;
    }
    let count = int(bytes, header + 4)?;
    if count > 16_384 {
        return None;
    }
    let offsets = (header + 12).next_multiple_of(8) + count * 4;
    let names = offsets + count * 4 + 4;
    let data = int(bytes, names - 4)?;
    let mut result = Images::new();
    let mut total = 0;
    for i in 0..count {
        let mut pos = names + int(bytes, offsets + i * 4)?;
        // A small 7-bit encoded byte count followed by a UTF-16LE key.
        let first = *bytes.get(pos)?;
        pos += 1;
        let mut len = (first & 127) as usize;
        if first >= 128 {
            let second = *bytes.get(pos)?;
            if second >= 128 {
                continue;
            }
            len += (second as usize) << 7;
            pos += 1;
        }
        let raw = bytes.get(pos..pos + len)?;
        let key: String = raw
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .map_while(|v| char::from_u32(v as u32))
            .collect();
        let Some(name) = key.strip_prefix("themes/defaultstyle/images/") else {
            continue;
        };
        if !name.ends_with(".png") && !name.ends_with(".jpg") {
            continue;
        }
        let at = data + int(bytes, pos + len)?;
        if bytes.get(at) != Some(&33) {
            continue;
        }
        let size = int(bytes, at + 1)?;
        // Do not expand repeated offsets beyond the size of the file.
        total += size;
        if total > bytes.len() {
            return None;
        }
        let image = bytes.get(at + 5..at + 5 + size)?;
        result.insert(name.to_owned(), image.to_vec());
    }
    (!result.is_empty()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_tables_are_skipped() {
        assert!(resources(&[0xce, 0xca, 0xef, 0xbe, 0, 0, 0, 0, 255, 255, 255, 255]).is_none());
        assert!(table(&[0; 64]).is_none());
    }

    #[test]
    #[ignore = "Needs a local DayZ installation"]
    fn installed_theme() {
        load(&crate::locator::GamePaths::locate().unwrap().game_dir);
        for name in [
            "bg_1.jpg",
            "dayz_logo.png",
            "options.png",
            "filter_inactive.png",
            "toolbar_button_addsteammod.png",
            "toolbar_button_addlocalmod.png",
            "dlc_entry_1151700.jpg",
            "dlc_entry_2968040.jpg",
            "dlc_entry_3816030.jpg",
            "owned_banner.png",
            "markallasread.png",
            "favorite.png",
            "not_favorite.png",
            "password.png",
            "modded.png",
            "serverbrowser_battleye.png",
            "day_slow.png",
            "night_slow.png",
            "diff-3pv.png",
            "sb_ip.png",
            "sb_map.png",
            "refresh.png",
            "sort.png",
        ] {
            assert!(image::load_from_memory(get(name)).is_ok(), "{name}");
        }
    }
}
