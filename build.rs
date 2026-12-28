use image::{
    codecs::ico::{IcoEncoder, IcoFrame},
    imageops::FilterType,
    ColorType,
};
use std::{
    env,
    fs::{self, File},
    path::PathBuf,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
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
