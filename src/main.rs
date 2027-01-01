#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! dayz-launcher-rs — Rust rewrite of the DayZ launcher core.
//!
//! Ported from the decompiled DayZLauncher.exe (ILSpy output in ~/dayz-re/launcher/decompiled).
//! CLI parity first; the WPF GUI gets an egui port on top of this same core.

mod bincache;
mod cleaner;
mod dayz_config;
mod diagnostics;
mod executor;
mod gui;
mod instance;
mod local_server;
mod locator;
mod integrity;
mod mod_graph;
mod packcode;
mod perf;
mod preflight;
mod protocol;
mod news;
mod params;
mod presets;
mod profiles;
mod settings;
mod updates;
mod warmup;
mod winproc;

use std::sync::mpsc;
use std::time::Duration;

use executor::{BattlEyeLogMode, BeEvent, GameExecutor};
use locator::GamePaths;
use params::{parameters_contains_server, CommandParameters};

const ICON_64_RGBA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon_64.rgba"));
const ICON_16_RGBA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon_16.rgba"));

fn launcher_icon(size: u32) -> egui::IconData {
    match size {
        64 => egui::IconData {
            rgba: ICON_64_RGBA.to_vec(),
            width: 64,
            height: 64,
        },
        16 => egui::IconData {
            rgba: ICON_16_RGBA.to_vec(),
            width: 16,
            height: 16,
        },
        _ => {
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
    perf::init();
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
    perf::mark(&perf::ELEVATION_MS);

    let cmd = CommandParameters::parse(&args);
    let paths = GamePaths::locate()?;
    perf::mark(&perf::PATHS_MS);
    tracing::info!(
        "game dir: {:?}, BE exe exists: {}",
        paths.game_dir,
        paths.battl_eye_exe.exists()
    );

    // -nolauncher: headless launch path (used by Steam "Play" with launch options).
    if cmd.no_launcher {
        let executor = GameExecutor::new(paths);
        let use_be = cmd.use_battl_eye && !parameters_contains_server(&cmd.non_launcher_parameters);
        let args = preflight::headless(&executor.paths.game_dir, cmd.non_launcher_parameters)?;
        return headless_run(&executor, &args, use_be);
    }

    #[cfg(debug_assertions)]
    let allow_single_instance = std::env::var_os("DAYZ_UI_CAPTURE").is_none();
    #[cfg(not(debug_assertions))]
    let allow_single_instance = true;

    let instance_guard = if allow_single_instance {
        match instance::acquire(cmd.connect_uri.as_ref()) {
            instance::AcquireResult::Primary(guard) => Some(guard),
            instance::AcquireResult::ForwardedToExisting => {
                tracing::info!("Forwarded launch to existing instance");
                return Ok(());
            }
            instance::AcquireResult::ExistingUnreachable => {
                tracing::warn!("Existing instance mutex present but IPC pipe unreachable");
                None
            }
        }
    } else {
        None
    };

    let views = if cmd.safe_mode {
        gui::initial_views(true)
    } else {
        gui::initial_views(false)
    };
    let sw = cmd.disable_hw_acceleration || views.software;

    // GUI mode: egui port of the WPF shell.
    let options = eframe::NativeOptions {
        hardware_acceleration: if sw {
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
    perf::mark(&perf::WINDOW_CREATE_MS);
    eframe::run_native(
        "DayZ Launcher",
        options,
        Box::new(move |cc| Box::new(gui::LauncherApp::new(cc, &cmd, paths, views, instance_guard))),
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

    if let Some(pid) = game_pid {
        winproc::wait_for_process_exit(pid, crate::locator::GAME_EXE_64);
        println!("game process {} gone", pid);
    } else {
        let _ = child.wait();
    }
    } else {
        let status = child.wait()?;
        println!("game exited with {:?}", status.code());
    }
    Ok(())
}

/// Elevation parity: if every steam.exe process is elevated, relaunch ourselves
/// with runas and a "restart restartAsPriviledged" token (their typo, kept).
fn elevate_to_steam_level(args: &[String]) -> anyhow::Result<bool> {
    if !winproc::steam_all_elevated() {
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
        .env_remove("PSModulePath")
        .args(["-NoProfile", "-Command", &ps])
        .status()?;
    Ok(status.success())
}
