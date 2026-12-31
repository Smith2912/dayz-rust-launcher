use image::{
    codecs::ico::{IcoEncoder, IcoFrame},
    imageops::FilterType,
    ColorType, DynamicImage,
};
use std::{
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

fn composite_icon_on_canvas(
    width: u32,
    height: u32,
    icon_size: u32,
    icon_x: u32,
    icon_y: u32,
    accent_strip_h: u32,
    icon: &DynamicImage,
) -> Vec<u8> {
    let mut rgb = vec![0u8; (width * height * 3) as usize];
    for y in 0..height {
        for x in 0..width {
            let color = if y < accent_strip_h {
                [0xB2u8, 0x00, 0x00] // DayZ Red top accent strip
            } else if x + 1 == width || y + 1 == height {
                [0x1F, 0x24, 0x21] // Subtle right/bottom border
            } else {
                [0x0E, 0x11, 0x0F] // Dark launcher canvas
            };
            let idx = ((y * width + x) * 3) as usize;
            rgb[idx..idx + 3].copy_from_slice(&color);
        }
    }

    let resized = icon
        .resize_exact(icon_size, icon_size, FilterType::Lanczos3)
        .into_rgba8();
    for sy in 0..icon_size {
        let dy = icon_y + sy;
        if dy >= height {
            continue;
        }
        for sx in 0..icon_size {
            let dx = icon_x + sx;
            if dx >= width {
                continue;
            }
            let src = resized.get_pixel(sx, sy).0;
            let a = u32::from(src[3]);
            if a == 0 {
                continue;
            }
            let inv = 255 - a;
            let idx = ((dy * width + dx) * 3) as usize;
            for c in 0..3 {
                rgb[idx + c] =
                    ((u32::from(src[c]) * a + u32::from(rgb[idx + c]) * inv + 127) / 255) as u8;
            }
        }
    }
    rgb
}

fn write_bmp_24(path: &Path, width: u32, height: u32, rgb: &[u8]) -> std::io::Result<()> {
    let row_bytes = (width as usize * 3).div_ceil(4) * 4;
    let img_bytes = row_bytes * height as usize;
    let file_size = 54u32 + img_bytes as u32;
    let mut file = File::create(path)?;

    // BITMAPFILEHEADER (14 bytes)
    file.write_all(b"BM")?;
    file.write_all(&file_size.to_le_bytes())?;
    file.write_all(&0u32.to_le_bytes())?;
    file.write_all(&54u32.to_le_bytes())?;

    // BITMAPINFOHEADER (40 bytes)
    file.write_all(&40u32.to_le_bytes())?;
    file.write_all(&(width as i32).to_le_bytes())?;
    file.write_all(&(height as i32).to_le_bytes())?; // positive = bottom-up
    file.write_all(&1u16.to_le_bytes())?; // planes
    file.write_all(&24u16.to_le_bytes())?; // bits per pixel
    file.write_all(&0u32.to_le_bytes())?; // BI_RGB
    file.write_all(&(img_bytes as u32).to_le_bytes())?;
    file.write_all(&2835i32.to_le_bytes())?; // ~72 DPI X
    file.write_all(&2835i32.to_le_bytes())?; // ~72 DPI Y
    file.write_all(&0u32.to_le_bytes())?;
    file.write_all(&0u32.to_le_bytes())?;

    let mut row = vec![0u8; row_bytes];
    for y in (0..height).rev() {
        row.fill(0);
        let src_row = (y * width * 3) as usize;
        for x in 0..width as usize {
            let s = src_row + x * 3;
            let d = x * 3;
            // RGB -> BGR
            row[d] = rgb[s + 2];
            row[d + 1] = rgb[s + 1];
            row[d + 2] = rgb[s];
        }
        file.write_all(&row)?;
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.png");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let icon = image::open("assets/icon.png")?;

    // Pre-bake 64x64 and 16x16 RGBA icons so startup avoids decoding PNG + Lanczos3 resize.
    for size in [16u32, 64u32] {
        let rgba = icon
            .resize_exact(size, size, FilterType::Lanczos3)
            .into_rgba8();
        fs::write(out_dir.join(format!("icon_{size}.rgba")), rgba.as_raw())?;
    }

    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return Ok(());
    }

    // Generate crisp high-DPI installer wizard bitmaps (zero extra dependencies).
    let banner_rgb = composite_icon_on_canvas(328, 628, 200, 64, 194, 6, &icon);
    write_bmp_24(&out_dir.join("wizard_banner.bmp"), 328, 628, &banner_rgb)?;
    let small_rgb = composite_icon_on_canvas(110, 116, 82, 14, 18, 3, &icon);
    write_bmp_24(&out_dir.join("wizard_small.bmp"), 110, 116, &small_rgb)?;

    let path = out_dir.join("launcher.ico");
    let mut frames = Vec::new();
    for size in [16, 20, 24, 32, 40, 48, 64, 96, 128, 256] {
        let rgba = icon
            .resize_exact(size, size, FilterType::Lanczos3)
            .into_rgba8();
        frames.push(IcoFrame::as_png(&rgba, size, size, ColorType::Rgba8)?);
    }
    IcoEncoder::new(File::create(&path)?).encode_images(&frames)?;
    winresource::WindowsResource::new()
        .set_icon(path.to_str().ok_or("Invalid resource path")?)
        .set("ProductName", "DayZ Rust Launcher")
        .set("FileDescription", "DayZ Rust Launcher")
        .set("OriginalFilename", "dayz-launcher-rs.exe")
        .compile()?;
    Ok(())
}
