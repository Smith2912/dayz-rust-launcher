//! DirectWrite display metrics for the launcher's grid-aligned Windows text.
//! Shares one DirectWrite factory/collection, uses O(1) flat Latin-1 glyph lookup
//! + FxHashMap kerning, and persists our own rasterized Arial atlas in
//!   `%LOCALAPPDATA%\dayz-launcher-rs\font-cache-v1.bin` keyed on font metadata.
use super::*;
use crate::bincache;
use rustc_hash::FxHashMap;
use std::{
    collections::HashMap,
    mem::ManuallyDrop,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::UNIX_EPOCH,
};
use windows::{
    core::{w, ComInterface},
    Win32::{
        Foundation::{BOOL, RECT},
        Graphics::DirectWrite::*,
    },
};

const FONT_CACHE_MAGIC: &[u8; 8] = b"DZFNT001";
const FONT_CACHE_VERSION: u32 = 1;
const EXTRA_CHARS: &str = "‘’“”—–…•™€↗";
static WARM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Clone, Copy)]
struct FontStamp {
    regular_len: u64,
    regular_mtime: u64,
    bold_len: u64,
    bold_mtime: u64,
}

impl FontStamp {
    fn current() -> Self {
        let stat = |name: &str| -> (u64, u64) {
            let Some(windir) = std::env::var_os("WINDIR") else {
                return (0, 0);
            };
            let p = PathBuf::from(windir).join("Fonts").join(name);
            let Ok(meta) = p.metadata() else {
                return (0, 0);
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos().min(u64::MAX as u128) as u64);
            (meta.len(), mtime)
        };
        let (regular_len, regular_mtime) = stat("arial.ttf");
        let (bold_len, bold_mtime) = stat("arialbd.ttf");
        Self {
            regular_len,
            regular_mtime,
            bold_len,
            bold_mtime,
        }
    }

    fn matches(&self, other: &Self) -> bool {
        self.regular_len == other.regular_len
            && self.regular_mtime == other.regular_mtime
            && self.bold_len == other.bold_len
            && self.bold_mtime == other.bold_mtime
    }
}

pub(super) struct Face {
    atlas: egui::TextureHandle,
    ascii: [Option<(Rect, f32)>; 256],
    extra: [(char, Option<(Rect, f32)>); 12],
    extra_len: usize,
    kerning: FxHashMap<(u16, u16), f32>,
    cell: f32,
    baseline: f32,
    size: f32,
}

#[derive(Clone)]
struct CachedRaster {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
    glyphs: Vec<(char, Rect, f32)>,
    kerning: Vec<(u16, u16, f32)>,
    cell: f32,
    baseline: f32,
}

impl CachedRaster {
    fn into_face(self, ctx: &egui::Context, size: f32, bold: bool) -> Arc<Face> {
        let mut pixels = Vec::with_capacity(self.alpha.len());
        for a in self.alpha {
            pixels.push(Color32::from_rgba_premultiplied(a, a, a, a));
        }
        let image = egui::ColorImage {
            size: [self.width as usize, self.height as usize],
            pixels,
        };
        let mut ascii = [None; 256];
        let mut extra = [('\0', None); 12];
        let mut extra_len = 0;
        for (ch, uv, adv) in self.glyphs {
            let code = ch as usize;
            if code < 256 {
                ascii[code] = Some((uv, adv));
            } else if extra_len < extra.len() {
                extra[extra_len] = (ch, Some((uv, adv)));
                extra_len += 1;
            }
        }
        let mut kerning =
            FxHashMap::with_capacity_and_hasher(self.kerning.len(), Default::default());
        for (l, r, v) in self.kerning {
            kerning.insert((l, r), v);
        }
        Arc::new(Face {
            atlas: ctx.load_texture(
                format!("Arial {size} {bold}"),
                image,
                egui::TextureOptions::NEAREST,
            ),
            ascii,
            extra,
            extra_len,
            kerning,
            cell: self.cell,
            baseline: self.baseline,
            size,
        })
    }
}

type CacheKey = (u32, bool);
struct DiskFontCache {
    stamp: FontStamp,
    entries: HashMap<CacheKey, CachedRaster>,
}

fn font_cache_path() -> Option<PathBuf> {
    session::path("font-cache-v1.bin")
}

fn load_disk_cache() -> DiskFontCache {
    let current = FontStamp::current();
    let Some(path) = font_cache_path() else {
        return DiskFontCache {
            stamp: current,
            entries: HashMap::new(),
        };
    };
    let Some(bytes) = bincache::load(&path, FONT_CACHE_MAGIC, FONT_CACHE_VERSION, 16 << 20) else {
        return DiskFontCache {
            stamp: current,
            entries: HashMap::new(),
        };
    };
    let parsed = (|| -> Option<DiskFontCache> {
        let mut r = bincache::Reader::new(&bytes);
        let stamp = FontStamp {
            regular_len: r.u64()?,
            regular_mtime: r.u64()?,
            bold_len: r.u64()?,
            bold_mtime: r.u64()?,
        };
        if !stamp.matches(&current) {
            return None;
        }
        let count = r.u32()? as usize;
        if count > 32 {
            return None;
        }
        let mut entries = HashMap::with_capacity(count);
        for _ in 0..count {
            let size_bits = r.u32()?;
            let bold = r.u8()? != 0;
            let width = r.u32()?;
            let height = r.u32()?;
            let cell = r.f32()?;
            let baseline = r.f32()?;
            let alpha = r.bytes()?.to_vec();
            if alpha.len() != (width as usize).checked_mul(height as usize)? {
                return None;
            }
            let gcount = r.u32()? as usize;
            if gcount > 1024 {
                return None;
            }
            let mut glyphs = Vec::with_capacity(gcount);
            for _ in 0..gcount {
                let ch = char::from_u32(r.u32()?)?;
                let x0 = r.f32()?;
                let y0 = r.f32()?;
                let x1 = r.f32()?;
                let y1 = r.f32()?;
                let adv = r.f32()?;
                glyphs.push((ch, Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)), adv));
            }
            let kcount = r.u32()? as usize;
            if kcount > 100_000 {
                return None;
            }
            let mut kerning = Vec::with_capacity(kcount);
            for _ in 0..kcount {
                let l = r.u16()?;
                let right = r.u16()?;
                let adj = r.f32()?;
                kerning.push((l, right, adj));
            }
            entries.insert(
                (size_bits, bold),
                CachedRaster {
                    width,
                    height,
                    alpha,
                    glyphs,
                    kerning,
                    cell,
                    baseline,
                },
            );
        }
        Some(DiskFontCache { stamp, entries })
    })();
    parsed.unwrap_or(DiskFontCache {
        stamp: current,
        entries: HashMap::new(),
    })
}

fn save_disk_cache(cache: &DiskFontCache) {
    let Some(path) = font_cache_path() else {
        return;
    };
    let mut w = bincache::Writer::with_capacity(256 * 1024);
    w.u64(cache.stamp.regular_len);
    w.u64(cache.stamp.regular_mtime);
    w.u64(cache.stamp.bold_len);
    w.u64(cache.stamp.bold_mtime);
    w.u32(cache.entries.len() as u32);
    for (&(size_bits, bold), entry) in &cache.entries {
        w.u32(size_bits);
        w.u8(u8::from(bold));
        w.u32(entry.width);
        w.u32(entry.height);
        w.f32(entry.cell);
        w.f32(entry.baseline);
        w.bytes(&entry.alpha);
        w.u32(entry.glyphs.len() as u32);
        for &(ch, uv, adv) in &entry.glyphs {
            w.u32(ch as u32);
            w.f32(uv.min.x);
            w.f32(uv.min.y);
            w.f32(uv.max.x);
            w.f32(uv.max.y);
            w.f32(adv);
        }
        w.u32(entry.kerning.len() as u32);
        for &(l, r, adj) in &entry.kerning {
            w.u16(l);
            w.u16(r);
            w.f32(adj);
        }
    }
    let payload = w.into_bytes();
    if let Err(e) = bincache::save(&path, FONT_CACHE_MAGIC, FONT_CACHE_VERSION, &payload) {
        tracing::warn!("Could not save font cache: {e}");
    }
}

fn disk_cache() -> &'static Mutex<DiskFontCache> {
    static CACHE: OnceLock<Mutex<DiskFontCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(load_disk_cache()))
}

struct SharedDWrite {
    factory: IDWriteFactory,
    family: IDWriteFontFamily,
}
// DirectWrite shared factory and font family are thread-safe read-only COM interfaces.
unsafe impl Send for SharedDWrite {}
unsafe impl Sync for SharedDWrite {}

fn shared_dwrite() -> Option<&'static SharedDWrite> {
    static DW: OnceLock<Option<SharedDWrite>> = OnceLock::new();
    DW.get_or_init(|| unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let mut collection = None;
        factory
            .GetSystemFontCollection(&mut collection, false)
            .ok()?;
        let collection = collection?;
        let (mut index, mut found) = (0, BOOL(0));
        collection
            .FindFamilyName(w!("Arial"), &mut index, &mut found)
            .ok()?;
        if !found.as_bool() {
            return None;
        }
        let family = collection.GetFontFamily(index).ok()?;
        Some(SharedDWrite { factory, family })
    })
    .as_ref()
}

fn raster(size: f32, bold: bool) -> Option<CachedRaster> {
    let dw = shared_dwrite()?;
    let chars: Vec<char> = (' '..='~')
        .chain('\u{a0}'..='ÿ')
        .chain(EXTRA_CHARS.chars())
        .collect();
    let codes = chars.iter().map(|&ch| ch as u32).collect::<Vec<_>>();
    let count = codes.len();
    let mut glyphs = vec![0u16; count];
    let mut metrics = vec![DWRITE_GLYPH_METRICS::default(); count];
    let mut font_metrics = DWRITE_FONT_METRICS::default();
    let cell = size.ceil() as usize + 10;
    let baseline = size.ceil() as i32 + 2;
    let cols = 24;
    let w = cols * cell;
    let h = count.div_ceil(cols) * cell;
    let mut alpha = vec![0u8; w * h];
    let mut table = Vec::with_capacity(count);
    let mut kerning = Vec::new();
    // All COM references are scoped to this call. The slices passed to DirectWrite
    // have exactly glyphCount elements and remain alive throughout the analysis.
    unsafe {
        let face = dw
            .family
            .GetFirstMatchingFont(
                if bold {
                    DWRITE_FONT_WEIGHT_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            )
            .ok()?
            .CreateFontFace()
            .ok()?;
        face.GetMetrics(&mut font_metrics);
        face.GetGlyphIndices(codes.as_ptr(), count as u32, glyphs.as_mut_ptr())
            .ok()?;
        face.GetGdiCompatibleGlyphMetrics(
            size,
            1.,
            None,
            size == 21.,
            glyphs.as_ptr(),
            count as u32,
            metrics.as_mut_ptr(),
            false,
        )
        .ok()?;
        // Get actual pair adjustments from the face, rounding once in display pixels.
        if size != 21. {
            if let Ok(face1) = face.cast::<IDWriteFontFace1>() {
                let mut pairs = Vec::with_capacity(count * count * 2);
                for &left in &glyphs {
                    for &right in &glyphs {
                        pairs.extend([left, right]);
                    }
                }
                let mut adjustments = vec![0i32; pairs.len()];
                if face1
                    .GetKerningPairAdjustments(
                        pairs.len() as u32,
                        pairs.as_ptr(),
                        adjustments.as_mut_ptr(),
                    )
                    .is_ok()
                {
                    let scale = size / font_metrics.designUnitsPerEm as f32;
                    for (i, adjustment) in adjustments.iter().step_by(2).enumerate() {
                        let adjust = (*adjustment as f32 * scale).round();
                        if adjust != 0. {
                            let l = chars[i / count] as u16;
                            let r = chars[i % count] as u16;
                            kerning.push((l, r, adjust));
                        }
                    }
                }
            }
        }
        let advances = vec![cell as f32; cols];
        let mut mask = vec![0u8; w * cell * 3];
        const LEVELS: [u8; 7] = [0, 49, 92, 134, 171, 207, 241];
        for (row, indices) in glyphs.chunks(cols).enumerate() {
            let mut run = DWRITE_GLYPH_RUN {
                fontFace: ManuallyDrop::new(Some(face.clone())),
                fontEmSize: size,
                glyphCount: indices.len() as u32,
                glyphIndices: indices.as_ptr(),
                glyphAdvances: advances.as_ptr(),
                ..Default::default()
            };
            let result = dw.factory.CreateGlyphRunAnalysis(
                &run,
                1.,
                None,
                DWRITE_RENDERING_MODE_GDI_CLASSIC,
                DWRITE_MEASURING_MODE_GDI_CLASSIC,
                4.,
                baseline as f32,
            );
            ManuallyDrop::drop(&mut run.fontFace);
            let analysis = result.ok()?;
            let bounds = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: cell as i32,
            };
            analysis
                .CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &bounds, &mut mask)
                .ok()?;
            for (dst, rgb) in alpha[row * w * cell..].iter_mut().zip(mask.as_chunks::<3>().0) {
                *dst = LEVELS[(rgb[1] as usize * 6 + 127) / 255];
            }
        }
    }
    for (i, ch) in chars.into_iter().enumerate() {
        if glyphs[i] == 0 {
            continue;
        }
        let advance =
            (metrics[i].advanceWidth as f32 * size / font_metrics.designUnitsPerEm as f32).round();
        let uv = rect(
            (i % cols * cell) as f32 / w as f32,
            (i / cols * cell) as f32 / h as f32,
            cell as f32 / w as f32,
            cell as f32 / h as f32,
        );
        table.push((ch, uv, advance));
    }
    Some(CachedRaster {
        width: w as u32,
        height: h as u32,
        alpha,
        glyphs: table,
        kerning,
        cell: cell as f32,
        baseline: baseline as f32,
    })
}

/// Pre-warm the standard launcher display font sizes into `font-cache-v1.bin`
/// on a background thread so Frame 2+ has zero DirectWrite stalls.
pub(super) fn prewarm_standard() {
    const STANDARD: &[(f32, bool)] = &[
        (14.0, false),
        (17.0, false),
        (21.0, false),
        (28.0, false),
        (20.0, true),
    ];
    let missing: Vec<(f32, bool)> = {
        let guard = disk_cache().lock().unwrap();
        STANDARD
            .iter()
            .copied()
            .filter(|&(sz, bold)| !guard.entries.contains_key(&(sz.to_bits(), bold)))
            .collect()
    };
    if missing.is_empty() {
        WARM.store(true, std::sync::atomic::Ordering::Release);
        return;
    }
    let mut built = Vec::with_capacity(missing.len());
    for (sz, bold) in missing {
        if let Some(entry) = raster(sz, bold) {
            built.push(((sz.to_bits(), bold), entry));
        }
    }
    if !built.is_empty() {
        let mut guard = disk_cache().lock().unwrap();
        for (k, v) in built {
            guard.entries.insert(k, v);
        }
        save_disk_cache(&guard);
    }
    WARM.store(true, std::sync::atomic::Ordering::Release);
}

#[cfg(debug_assertions)]
pub(super) fn mark_warm() {
    prewarm_standard();
}

fn fetch_or_raster(size: f32, bold: bool) -> Option<CachedRaster> {
    let key = (size.to_bits(), bold);
    if let Some(entry) = disk_cache().lock().unwrap().entries.get(&key).cloned() {
        return Some(entry);
    }
    let entry = raster(size, bold)?;
    let mut guard = disk_cache().lock().unwrap();
    guard.entries.insert(key, entry.clone());
    save_disk_cache(&guard);
    Some(entry)
}

pub(super) fn face(p: &egui::Painter, size: f32, bold: bool) -> Option<Arc<Face>> {
    if p.ctx().pixels_per_point() != 1. || !WARM.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    let size = if size == 16. { 17. } else { size };
    let key = egui::Id::new(("display-face", size.to_bits(), bold));
    if let Some(cached) = p.ctx().data_mut(|d| d.get_temp::<Option<Arc<Face>>>(key)) {
        return cached;
    }
    let value = fetch_or_raster(size, bold).map(|r| r.into_face(p.ctx(), size, bold));
    p.ctx().data_mut(|d| d.insert_temp(key, value.clone()));
    value
}

impl Face {
    #[inline]
    fn glyph(&self, ch: char) -> Option<(Rect, f32)> {
        let code = ch as usize;
        if code < 256 {
            return self.ascii[code];
        }
        for &(c, entry) in &self.extra[..self.extra_len] {
            if c == ch {
                return entry;
            }
        }
        None
    }

    pub(super) fn width(&self, label: &str) -> Option<f32> {
        let mut prev = 0u16;
        let mut total = 0f32;
        for ch in label.chars() {
            let (_, adv) = self.glyph(ch)?;
            let code = ch as u16;
            if prev != 0 {
                if let Some(&adj) = self.kerning.get(&(prev, code)) {
                    total += adj;
                }
            }
            prev = code;
            total += adv;
        }
        Some(total)
    }

    pub(super) fn draw(&self, p: &egui::Painter, at: egui::Pos2, label: &str, color: Color32) {
        let mut mesh = egui::Mesh::with_texture(self.atlas.id());
        let mut x = at.x.round();
        let y = at.y.round() - self.baseline;
        let mut prev = 0u16;
        for ch in label.chars() {
            let code = ch as u16;
            if prev != 0 {
                if let Some(&adj) = self.kerning.get(&(prev, code)) {
                    x += adj;
                }
            }
            prev = code;
            if let Some((uv, dx)) = self.glyph(ch) {
                if !ch.is_whitespace() {
                    mesh.add_rect_with_uv(rect(x - 4., y, self.cell, self.cell), uv, color);
                }
                x += dx;
            }
        }
        p.add(mesh);
    }

    fn line(
        &self,
        p: &egui::Painter,
        at: egui::Pos2,
        align: Align2,
        label: &str,
        color: Color32,
    ) -> Option<Rect> {
        let width = self.width(label)?;
        let r = align.anchor_size(at, vec2(width, self.size + 2.));
        self.draw(
            p,
            pos2(r.left(), r.center().y + (self.size * 0.35).round()),
            label,
            color,
        );
        Some(r)
    }
}

pub(super) fn label(
    p: &egui::Painter,
    at: egui::Pos2,
    align: Align2,
    label: impl AsRef<str>,
    size: f32,
    color: Color32,
) -> Rect {
    let label = label.as_ref();
    if let Some(r) = face(p, size, false).and_then(|f| f.line(p, at, align, label, color)) {
        return r;
    }
    p.text(at, align, label, FontId::proportional(size), color)
}

/// Display-mode text for single line controls. Keep egui for missing glyphs.
pub(super) trait DisplayText {
    fn display_text(
        &self,
        at: egui::Pos2,
        align: Align2,
        text: impl AsRef<str>,
        font: FontId,
        color: Color32,
    ) -> Rect;
}

impl DisplayText for egui::Painter {
    fn display_text(
        &self,
        at: egui::Pos2,
        align: Align2,
        text: impl AsRef<str>,
        font: FontId,
        color: Color32,
    ) -> Rect {
        let text = text.as_ref();
        if font.family == egui::FontFamily::Proportional {
            return label(self, at, align, text, font.size, color);
        }
        self.text(at, align, text, font, color)
    }
}

pub(super) fn paragraph(
    p: &egui::Painter,
    at: egui::Pos2,
    text: &str,
    max_width: f32,
    line_height: f32,
    color: Color32,
) -> bool {
    let Some(f) = face(p, 14., false) else {
        return false;
    };
    if f.width(text).is_none() {
        return false;
    }
    let mut y = at.y;
    let mut line = String::new();
    let mut width = 0.;
    let space = f.width(" ").unwrap();
    for word in text.split_whitespace() {
        let w = f.width(word).unwrap();
        if width != 0. && width + space + w > max_width {
            f.draw(p, pos2(at.x, y), &line, color);
            line.clear();
            width = 0.;
            y += line_height;
        }
        if !line.is_empty() {
            line.push(' ');
            width += space;
        }
        line.push_str(word);
        width += w;
    }
    f.draw(p, pos2(at.x, y), &line, color);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_advances_match_windows_arial() {
        let Some(r) = raster(14., false) else {
            return;
        };
        let mut adv = HashMap::new();
        for (ch, _, w) in r.glyphs {
            adv.insert(ch, w);
        }
        let width = |s: &str| s.chars().map(|c| adv[&c]).sum::<f32>();
        assert_eq!(
            width(
                "We are beyond thrilled to announce that the DayZ Badlands expansion has arrived!"
            ),
            526.
        );
        assert_eq!(
            width("Experimental branch of update 1.30 is now live on Steam!"),
            362.
        );
    }
}
