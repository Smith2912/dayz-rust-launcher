//! Read named images from the installed launcher's .NET resource table as data.
//! Uses a read-only Win32 file mapping and SIMD `memmem` scan. No assembly is
//! executed and no extracted artwork is ever written to disk.
use memchr::memmem;
use std::{collections::HashMap, os::windows::ffi::OsStrExt, path::Path, sync::OnceLock};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, GetFileSizeEx, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_SHARE_READ,
            OPEN_EXISTING,
        },
        System::Memory::{
            CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ,
            MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READONLY,
        },
    },
};

type Images = HashMap<String, Vec<u8>>;
static ART: OnceLock<Images> = OnceLock::new();

pub(super) const UI_ASSETS: &[(&str, &str)] = &[
    ("scene", "bg_1.jpg"),
    ("logo", "dayz_logo.png"),
    ("options", "options.png"),
    ("filter", "filter_inactive.png"),
    ("Steam Workshop", "toolbar_button_addsteammod.png"),
    ("add_local", "toolbar_button_addlocalmod.png"),
    ("DAYZ LIVONIA", "dlc_entry_1151700.jpg"),
    ("DAYZ FROSTLINE", "dlc_entry_2968040.jpg"),
    ("DAYZ BADLANDS", "dlc_entry_3816030.jpg"),
    ("owned", "owned_banner.png"),
    ("mark", "markallasread.png"),
    ("favorite", "favorite.png"),
    ("empty-star", "not_favorite.png"),
    ("lock", "password.png"),
    ("modded", "modded.png"),
    ("be", "serverbrowser_battleye.png"),
    ("day", "day_slow.png"),
    ("night", "night_slow.png"),
    ("perspective", "diff-3pv.png"),
    ("ip", "sb_ip.png"),
    ("map", "sb_map.png"),
    ("refresh", "refresh.png"),
    ("sort", "sort.png"),
];

struct MappedFile {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    mapping: HANDLE,
    file: HANDLE,
    len: usize,
}

impl MappedFile {
    fn open_readonly(path: &Path, max_bytes: u64) -> Option<Self> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            let file = CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                HANDLE::default(),
            )
            .ok()?;
            if file == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut size = 0i64;
            if GetFileSizeEx(file, &mut size).is_err() || size <= 0 || size as u64 > max_bytes {
                let _ = CloseHandle(file);
                return None;
            }
            let mapping = CreateFileMappingW(file, None, PAGE_READONLY, 0, 0, PCWSTR::null());
            let Ok(mapping) = mapping else {
                let _ = CloseHandle(file);
                return None;
            };
            if mapping.is_invalid() || mapping.0 == 0 {
                let _ = CloseHandle(file);
                return None;
            }
            let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, size as usize);
            if view.Value.is_null() {
                let _ = CloseHandle(mapping);
                let _ = CloseHandle(file);
                return None;
            }
            Some(Self {
                view,
                mapping,
                file,
                len: size as usize,
            })
        }
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.view.Value.cast::<u8>(), self.len) }
    }
}

impl Drop for MappedFile {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.mapping);
            let _ = CloseHandle(self.file);
        }
    }
}

fn load_map(game: &Path) -> Images {
    let root = game.join("Launcher");
    let preferred = root.join("en-US/DayZLauncher.resources.dll");
    let languages = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path().join("DayZLauncher.resources.dll"));
    for file in std::iter::once(preferred).chain(languages) {
        if let Some(mapped) = MappedFile::open_readonly(&file, 32 << 20) {
            if let Some(images) = resources(mapped.as_slice()) {
                return images;
            }
        }
    }
    tracing::warn!("DayZ launcher artwork unavailable. Using fallback icons.");
    Images::new()
}

#[cfg(test)]
pub(super) fn load(game: &Path) {
    let _ = ART.get_or_init(|| load_map(game));
}

/// Load the resource DLL via memory mapping and decode all UI assets in parallel
/// off the UI thread. Never writes extracted images to disk.
pub(super) fn load_and_decode(game: &Path) -> Vec<(&'static str, egui::ColorImage)> {
    let map = ART.get_or_init(|| load_map(game));
    let mut jobs: Vec<(&'static str, &[u8])> = Vec::with_capacity(UI_ASSETS.len());
    for &(key, filename) in UI_ASSETS {
        if let Some(bytes) = map.get(filename) {
            if !bytes.is_empty() {
                jobs.push((key, bytes.as_slice()));
            }
        }
    }
    if jobs.is_empty() {
        return Vec::new();
    }
    // Decode the large JPEG backdrop on its own worker while smaller assets share the rest.
    let (large, small): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|(k, _)| *k == "scene");
    let mut out = Vec::with_capacity(UI_ASSETS.len());
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(4);
        if !large.is_empty() {
            handles.push(scope.spawn(move || decode_batch(&large)));
        }
        let chunks = small.len().div_ceil(3).max(1);
        for chunk in small.chunks(chunks) {
            handles.push(scope.spawn(move || decode_batch(chunk)));
        }
        for h in handles {
            if let Ok(mut part) = h.join() {
                out.append(&mut part);
            }
        }
    });
    out
}

fn decode_batch(items: &[(&'static str, &[u8])]) -> Vec<(&'static str, egui::ColorImage)> {
    let mut decoded = Vec::with_capacity(items.len());
    for &(key, bytes) in items {
        if let Ok(img) = image::load_from_memory(bytes) {
            let rgba = img.to_rgba8();
            let pixels = egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width() as usize, rgba.height() as usize],
                rgba.as_raw(),
            );
            decoded.push((key, pixels));
        }
    }
    decoded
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
    let finder = memmem::Finder::new(&[0xce, 0xca, 0xef, 0xbe]);
    finder.find_iter(dll).find_map(|i| table(&dll[i..]))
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
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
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
        let game = crate::locator::GamePaths::locate().unwrap().game_dir;
        load(&game);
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
        let decoded = load_and_decode(&game);
        assert_eq!(decoded.len(), UI_ASSETS.len());
    }
}
