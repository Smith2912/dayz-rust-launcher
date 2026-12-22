use image::{
    codecs::ico::{IcoEncoder, IcoFrame},
    imageops::FilterType,
    ColorType,
};
use std::{env, fs::File, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=assets/icon.png");
    println!("cargo:rerun-if-changed=Cargo.toml");
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return Ok(());
    }

    let icon = image::open("assets/icon.png")?;
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("launcher.ico");
    let mut frames = Vec::new();
    for size in [16, 20, 24, 32, 40, 48, 64, 96, 128, 256] {
        let rgba = icon
            .resize_exact(size, size, FilterType::Lanczos3)
            .to_rgba8();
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
