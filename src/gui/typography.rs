//! DirectWrite display metrics for the launcher's grid-aligned Windows text.
//! One small atlas per face and size. Other scripts and scales use egui's font fallback.
use super::*;
use std::{collections::HashMap, mem::ManuallyDrop, sync::Arc};
use windows::{
    core::{w, ComInterface},
    Win32::{
        Foundation::{BOOL, RECT},
        Graphics::DirectWrite::*,
    },
};

pub(super) struct Face {
    atlas: egui::TextureHandle,
    glyphs: HashMap<char, (Rect, f32)>,
    kerning: HashMap<(char, char), f32>,
    cell: f32,
    baseline: f32,
    size: f32,
}

struct Raster {
    image: egui::ColorImage,
    glyphs: HashMap<char, (Rect, f32)>,
    kerning: HashMap<(char, char), f32>,
    cell: f32,
    baseline: f32,
}
fn raster(size: f32, bold: bool) -> Option<Raster> {
    let chars: Vec<char> = (' '..='~')
        .chain('\u{a0}'..='ÿ')
        .chain("‘’“”—–…•™€↗".chars())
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
    let mut image = egui::ColorImage::new([w, h], Color32::TRANSPARENT);
    let mut table = HashMap::new();
    let mut kerning = HashMap::new();
    // All COM references are scoped to this call. The slices passed to DirectWrite
    // have exactly glyphCount elements and remain alive throughout the analysis.
    unsafe {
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
        let face = collection
            .GetFontFamily(index)
            .ok()?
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
                for (i, adjustment) in adjustments.iter().step_by(2).enumerate() {
                    let adjust =
                        (*adjustment as f32 * size / font_metrics.designUnitsPerEm as f32).round();
                    if size != 21. && adjust != 0. {
                        kerning.insert((chars[i / count], chars[i % count]), adjust);
                    }
                }
            }
        }
        let advances = vec![cell as f32; cols];
        for (row, indices) in glyphs.chunks(cols).enumerate() {
            let mut run = DWRITE_GLYPH_RUN {
                fontFace: ManuallyDrop::new(Some(face.clone())),
                fontEmSize: size,
                glyphCount: indices.len() as u32,
                glyphIndices: indices.as_ptr(),
                glyphAdvances: advances.as_ptr(),
                ..Default::default()
            };
            let result = factory.CreateGlyphRunAnalysis(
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
            let mut mask = vec![0u8; w * cell * 3];
            analysis
                .CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &bounds, &mut mask)
                .ok()?;
            for (pixel, rgb) in image.pixels[row * w * cell..]
                .iter_mut()
                .zip(mask.chunks_exact(3))
            {
                // WPF display mode samples the center subpixel for grayscale.
                // The seven classic grid coverage levels were measured on white
                // text over black. Keep the texture premultiplied in display space.
                let a = [0, 49, 92, 134, 171, 207, 241][(rgb[1] as usize * 6 + 127) / 255];
                *pixel = Color32::from_rgba_premultiplied(a, a, a, a);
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
        table.insert(ch, (uv, advance));
    }
    Some(Raster {
        image,
        glyphs: table,
        kerning,
        cell: cell as f32,
        baseline: baseline as f32,
    })
}

pub(super) fn face(p: &egui::Painter, size: f32, bold: bool) -> Option<Arc<Face>> {
    if p.ctx().pixels_per_point() != 1. {
        return None;
    }
    let size = if size == 16. { 17. } else { size };
    let key = egui::Id::new(("display-face", size.to_bits(), bold));
    if let Some(cached) = p.ctx().data_mut(|d| d.get_temp::<Option<Arc<Face>>>(key)) {
        return cached;
    }
    let value = raster(size, bold).map(
        |Raster {
             image,
             glyphs,
             kerning,
             cell,
             baseline,
         }| {
            Arc::new(Face {
                atlas: p.ctx().load_texture(
                    format!("Arial {size} {bold}"),
                    image,
                    egui::TextureOptions::NEAREST,
                ),
                glyphs,
                kerning,
                cell,
                baseline,
                size,
            })
        },
    );
    p.ctx().data_mut(|d| d.insert_temp(key, value.clone()));
    value
}
impl Face {
    pub(super) fn width(&self, label: &str) -> Option<f32> {
        let mut prev = '\0';
        label
            .chars()
            .map(|ch| {
                let dx =
                    self.glyphs.get(&ch)?.1 + self.kerning.get(&(prev, ch)).copied().unwrap_or(0.);
                prev = ch;
                Some(dx)
            })
            .sum()
    }
    pub(super) fn draw(&self, p: &egui::Painter, at: egui::Pos2, label: &str, color: Color32) {
        let mut mesh = egui::Mesh::with_texture(self.atlas.id());
        let mut x = at.x.round();
        let mut prev = '\0';
        for ch in label.chars() {
            x += self.kerning.get(&(prev, ch)).copied().unwrap_or(0.);
            prev = ch;
            if let Some(&(uv, dx)) = self.glyphs.get(&ch) {
                if !ch.is_whitespace() {
                    mesh.add_rect_with_uv(
                        rect(x - 4., at.y.round() - self.baseline, self.cell, self.cell),
                        uv,
                        color,
                    );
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
        text: impl ToString,
        font: FontId,
        color: Color32,
    ) -> Rect;
}
impl DisplayText for egui::Painter {
    fn display_text(
        &self,
        at: egui::Pos2,
        align: Align2,
        text: impl ToString,
        font: FontId,
        color: Color32,
    ) -> Rect {
        let text = text.to_string();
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
        let Some(Raster { glyphs: map, .. }) = raster(14., false) else {
            return;
        };
        let width = |s: &str| s.chars().map(|c| map[&c].1).sum::<f32>();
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
