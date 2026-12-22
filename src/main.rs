#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! dayz-launcher-rs — Rust rewrite of the DayZ launcher core.
//!
//! Ported from the decompiled DayZLauncher.exe (ILSpy output in ~/dayz-re/launcher/decompiled).
//! CLI parity first; the WPF GUI gets an egui port on top of this same core.

mod executor;
mod gui;
mod locator;
mod integrity;
mod preflight;
mod news;
mod params;
mod presets;
mod settings;

use std::sync::mpsc;
use std::time::Duration;

use executor::{BattlEyeLogMode, BeEvent, GameExecutor};
use locator::GamePaths;
use params::{parameters_contains_server, CommandParameters};

fn launcher_icon(size: u32) -> egui::IconData {
    let pixels = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .expect("built-in launcher icon")
        .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    egui::IconData {
        rgba: pixels.into_raw(),
        width: size,
        height: size,
    }
}

fn main() -> anyhow::Result<()> {
    let result = run();
    if let Err(e) = &result {
        if !std::env::args().any(|v| v.eq_ignore_ascii_case("-nolauncher")) {
            rfd::MessageDialog::new()
                .set_title("DayZ Launcher")
                .set_level(rfd::MessageLevel::Error)
                .set_description(e.to_string())
                .show();
        }
    }
    result
}
fn run() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,dayz_launcher_rs=debug".into()),
        )
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    tracing::info!("launcher started with {} arguments", args.len());

    // ElevateToSteamLevel: if Steam itself is running elevated, relaunch us elevated.
    if elevate_to_steam_level(&args)? {
        return Ok(());
    }

    let cmd = CommandParameters::parse(&args);
    let paths = GamePaths::locate()?;
    tracing::info!(
        "game dir: {:?}, BE exe exists: {}",
        paths.game_dir,
        paths.battl_eye_exe.exists()
    );

    let executor = GameExecutor::new(paths);

    // -nolauncher: headless launch path (used by Steam "Play" with launch options).
    if cmd.no_launcher {
        let use_be = cmd.use_battl_eye && !parameters_contains_server(&cmd.non_launcher_parameters);
        let args = preflight::headless(&executor.paths.game_dir, cmd.non_launcher_parameters)?;
        return headless_run(&executor, &args, use_be);
    }

    // GUI mode: egui port of the WPF shell.
    let options = eframe::NativeOptions {
        hardware_acceleration: if cmd.disable_hw_acceleration
            || (!cmd.safe_mode && gui::software_rendering())
        {
            eframe::HardwareAcceleration::Off
        } else {
            eframe::HardwareAcceleration::Preferred
        },
        viewport: eframe::egui::ViewportBuilder::default()
            .with_icon(launcher_icon(64))
            .with_inner_size([1248.0, 841.0])
            .with_decorations(false)
            .with_resizable(true),
        ..Default::default()
    };
    eframe::run_native(
        "DayZ Launcher",
        options,
        Box::new(move |cc| Box::new(gui::LauncherApp::new(cc, &cmd))),
    )
    .map_err(|e| anyhow::anyhow!("gui failed: {e}"))
}

fn headless_run(
    executor: &GameExecutor,
    parameters: &[String],
    use_be: bool,
) -> anyhow::Result<()> {
    let mut child = executor.run_game(parameters, use_be, BattlEyeLogMode::DisplayConsoleWindow)?;

    if use_be {
        let stdout = child.stdout.take().expect("stdout piped");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            GameExecutor::pump_battl_eye_stdout(stdout, tx);
        });

        // React to BE status stream like LauncherViewModel does.
        let mut game_pid = None;
        while let Ok(ev) = rx.recv() {
            match ev {
                BeEvent::Status(s) => {
                    if s.is_error() {
                        eprintln!("BattlEye error state: {:?}", s);
                    }
                }
                BeEvent::StatusWithMessage(s, msg) => {
                    eprintln!("BattlEye {:?}: {}", s, msg);
                }
                BeEvent::GameLaunched => {
                    match executor::wait_for_game_process(Duration::from_secs(25)) {
                        Some(pid) => {
                            println!("game running under BE, pid {}", pid);
                            game_pid = Some(pid);
                        }
                        None => eprintln!("BE launched game but process not found within 25s"),
                    }
                }
                BeEvent::Eof => break,
            }
        }

        // When BE stream ends, wait for the game (if we know its pid) to exit.
        if let Some(pid) = game_pid {
            wait_for_pid(pid);
        } else {
            let _ = child.wait();
        }
    } else {
        let status = child.wait()?;
        println!("game exited with {:?}", status.code());
    }
    Ok(())
}

fn wait_for_pid(pid: u32) {
    // Poll until the pid disappears (CloseGameInstancies / exit monitoring parity).
    loop {
        std::thread::sleep(Duration::from_secs(5));
        let running = executor::find_game_processes();
        if !running.contains(&pid) {
            println!("game process {} gone", pid);
            break;
        }
    }
}

/// Elevation parity: if every steam.exe process is elevated, relaunch ourselves
/// with runas and a "restart restartAsPriviledged" token (their typo, kept).
fn elevate_to_steam_level(args: &[String]) -> anyhow::Result<bool> {
    let mut sys = sysinfo::System::new();
    sys.refresh_processes();
    let steam: Vec<_> = sys
        .processes()
        .iter()
        .filter(|(_, p)| p.name().eq_ignore_ascii_case("steam"))
        .collect();

    if steam.is_empty()
        || !steam
            .iter()
            .all(|(_, p)| process_is_elevated(p.pid().as_u32()))
    {
        return Ok(false);
    }
    if args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("restartAsPriviledged"))
    {
        return Ok(false);
    }

    let exe = std::env::current_exe()?;
    // UAC relaunch via PowerShell Start-Process -Verb RunAs.
    let arg_list = format!("restart restartAsPriviledged {}", params::join(args));
    let ps = format!(
        "Start-Process -FilePath '{}' -ArgumentList '{}' -Verb RunAs",
        exe.display().to_string().replace('\'', "''"),
        arg_list.replace('\'', "''")
    );
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps])
        .status()?;
    Ok(status.success())
}

fn process_is_elevated(pid: u32) -> bool {
    // ACCESS_DENIED on OpenProcess with QUERY_LIMITED_INFORMATION => elevated process.
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(desired: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return true; // ERROR_ACCESS_DENIED = 5 => elevated
        }
        CloseHandle(h);
    }
    false
}
