//! Port of GameExecutor + BattlEye status protocol.
//!
//! Launch without BE:  DayZ_x64.exe <params>
//! Launch with BE:     DayZ_BE.exe 0 1 <logMode> -exe DayZ_x64.exe <params>
//!
//! BattlEye talks back on stdout: a stream of status bytes. Statuses
//! InitializationFailed (6) and FileLoadingBlocked (11) are followed by a
//! 1-byte length + that many bytes of UTF-8 message.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sysinfo::System;

use crate::locator::GamePaths;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BattlEyeStatusCode {
    InstallingService = 0,
    Installed = 1,
    InstallFailed = 2,
    Starting = 3,
    StartFailed = 4,
    CommunicationFailed = 5,
    InitializationFailed = 6,
    Updating = 7,
    UpdateFailed = 8,
    LaunchingGame = 9,
    LaunchFailed = 10,
    FileLoadingBlocked = 11,
    StartFailedWillRetry = 12,
}

impl TryFrom<u8> for BattlEyeStatusCode {
    type Error = ();
    fn try_from(v: u8) -> Result<Self, Self::Error> {
        match v {
            0 => Ok(Self::InstallingService),
            1 => Ok(Self::Installed),
            2 => Ok(Self::InstallFailed),
            3 => Ok(Self::Starting),
            4 => Ok(Self::StartFailed),
            5 => Ok(Self::CommunicationFailed),
            6 => Ok(Self::InitializationFailed),
            7 => Ok(Self::Updating),
            8 => Ok(Self::UpdateFailed),
            9 => Ok(Self::LaunchingGame),
            10 => Ok(Self::LaunchFailed),
            11 => Ok(Self::FileLoadingBlocked),
            12 => Ok(Self::StartFailedWillRetry),
            _ => Err(()),
        }
    }
}

impl BattlEyeStatusCode {
    fn has_message(self) -> bool {
        matches!(self, Self::InitializationFailed | Self::FileLoadingBlocked)
    }
    pub fn is_error(self) -> bool {
        matches!(
            self,
            Self::InstallFailed
                | Self::StartFailed
                | Self::CommunicationFailed
                | Self::InitializationFailed
                | Self::UpdateFailed
                | Self::LaunchFailed
                | Self::FileLoadingBlocked
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattlEyeLogMode {
    /// BE console window visible; launcher arg "0"
    DisplayConsoleWindow,
    /// hidden console; launcher arg "1"
    ReportStatusToOutput,
}

impl BattlEyeLogMode {
    fn arg(self) -> &'static str {
        match self {
            Self::DisplayConsoleWindow => "0",
            Self::ReportStatusToOutput => "1",
        }
    }
}

pub enum BeEvent {
    Status(BattlEyeStatusCode),
    StatusWithMessage(BattlEyeStatusCode, String),
    /// BE signalled LaunchingGame; the real game process should appear shortly.
    GameLaunched,
    Eof,
}

pub struct GameExecutor {
    pub paths: GamePaths,
}

impl GameExecutor {
    pub fn new(paths: GamePaths) -> Self {
        Self { paths }
    }

    /// RunGame(parameters, use_battl_eye, log_mode) — returns the spawned child
    /// (the BE process when BE is used, the game otherwise).
    pub fn run_game(
        &self,
        parameters: &[String],
        use_battl_eye: bool,
        log_mode: BattlEyeLogMode,
    ) -> anyhow::Result<Child> {
        // BE is skipped for dedicated server launches (-server), same as original.
        let use_be = use_battl_eye && !crate::params::parameters_contains_server(parameters);

        if use_be {
            if !self.paths.battl_eye_exe.exists() {
                anyhow::bail!(
                    "BattlEye executable not found: {:?}",
                    self.paths.battl_eye_exe
                );
            }
            // DayZ_BE.exe 0 1 <logMode> -exe DayZ_x64.exe <params...>
            let mut args: Vec<String> = vec![
                "0".into(),
                "1".into(),
                log_mode.arg().into(),
                "-exe".into(),
                crate::locator::GAME_EXE_64.into(),
            ];
            args.extend_from_slice(parameters);

            let child = Command::new(&self.paths.battl_eye_exe)
                .args(&args)
                .current_dir(
                    self.paths
                        .battl_eye_exe
                        .parent()
                        .unwrap_or(std::path::Path::new(".")),
                )
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()?;

            tracing::info!("launched BattlEye: {:?}", self.paths.battl_eye_exe);
            Ok(child)
        } else {
            if !self.paths.game_exe.exists() {
                anyhow::bail!("game executable not found: {:?}", self.paths.game_exe);
            }
            let child = Command::new(&self.paths.game_exe)
                .args(parameters)
                .current_dir(&self.paths.game_dir)
                .spawn()?;
            tracing::info!("launched game directly: {:?}", self.paths.game_exe);
            Ok(child)
        }
    }

    /// Consume BE's stdout status stream. Blocks; call on a worker thread.
    /// Mirrors MonitorBattlEyeProcess: read byte -> status; message-bearing
    /// statuses read 1-byte length + payload.
    pub fn pump_battl_eye_stdout(mut stdout: impl Read, events: mpsc::Sender<BeEvent>) {
        loop {
            let mut b = [0u8; 1];
            match stdout.read_exact(&mut b) {
                Ok(_) => {}
                Err(_) => {
                    let _ = events.send(BeEvent::Eof);
                    break;
                }
            }
            let code = b[0];
            let status = match BattlEyeStatusCode::try_from(code) {
                Ok(s) => s,
                Err(_) => {
                    tracing::warn!("BE sent unknown status byte 0x{:02x}", code);
                    continue;
                }
            };
            tracing::info!("BE status: {:?} (0x{:02x})", status, code);

            if status.has_message() {
                let mut len = [0u8; 1];
                if stdout.read_exact(&mut len).is_ok() {
                    let n = len[0] as usize;
                    let mut msg = vec![0u8; n];
                    if stdout.read_exact(&mut msg).is_ok() {
                        let text = String::from_utf8_lossy(&msg).into_owned();
                        let _ = events.send(BeEvent::StatusWithMessage(status, text));
                        continue;
                    }
                }
            }

            if status == BattlEyeStatusCode::LaunchingGame {
                let _ = events.send(BeEvent::GameLaunched);
            } else {
                let _ = events.send(BeEvent::Status(status));
            }
        }
    }
}

/// FindGameProcesses: running DayZ_x64.exe instances, excluding dedicated
/// servers and buldozer (original used WMI Win32_Process CommandLine).
pub fn find_game_processes() -> Vec<u32> {
    let mut sys = System::new();
    sys.refresh_processes();

    let target = crate::locator::GAME_EXE_64.to_ascii_lowercase();
    let target_stem = target.trim_end_matches(".exe").to_string();
    let mut pids = Vec::new();
    for (pid, proc) in sys.processes() {
        let name = proc.name().to_lowercase();
        if name != target && name != target_stem {
            continue;
        }
        // sysinfo on Windows exposes cmdline via proc.cmd() -> Vec<String>
        let cmd = proc
            .cmd()
            .iter()
            .map(|s| s.to_lowercase())
            .collect::<Vec<_>>()
            .join(" ");
        if cmd.contains("-server") || cmd.contains("-buldozer") {
            tracing::info!("ignoring pid {} (server/buldozer instance)", pid);
            continue;
        }
        pids.push(pid.as_u32());
    }
    pids
}

/// GrabGameProcessAsync equivalent: wait up to `timeout` for a game pid to appear.
pub fn wait_for_game_process(timeout: Duration) -> Option<u32> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        std::thread::sleep(Duration::from_millis(500));
        let pids = find_game_processes();
        if let Some(pid) = pids.first().copied() {
            return Some(pid);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn child_receives_exact_arguments_on_both_paths() {
        // A temporary argv recorder stands in for both executables. This test
        // never opens the actual game or communicates with BattlEye.
        let dir = std::env::temp_dir().join(format!("dayz launcher argv {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("recorder.exe");
        let src = dir.join("recorder.rs");
        std::fs::write(&src,r#"fn main(){std::fs::write("args.txt",std::env::args().skip(1).collect::<Vec<_>>().join("\n")).unwrap()}"#).unwrap();
        assert!(Command::new("rustc")
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .status()
            .unwrap()
            .success());
        let executor = GameExecutor::new(GamePaths {
            game_dir: dir.clone(),
            game_exe: exe.clone(),
            battl_eye_exe: exe,
        });
        let args = [
            r"-mod=!Workshop\@Test Item;C:\More Mods\@Example",
            "-name=Two Words",
            "-password=example phrase",
            "-connect=127.0.0.1:2302",
        ]
        .map(String::from);
        for be in [false, true] {
            let mut child = executor
                .run_game(&args, be, BattlEyeLogMode::ReportStatusToOutput)
                .unwrap();
            assert!(child.wait().unwrap().success());
            let expected = if be {
                format!("0\n1\n1\n-exe\nDayZ_x64.exe\n{}", args.join("\n"))
            } else {
                args.join("\n")
            };
            assert_eq!(
                std::fs::read_to_string(dir.join("args.txt")).unwrap(),
                expected
            );
        }
        for name in ["args.txt", "recorder.rs", "recorder.exe", "recorder.pdb"] {
            let _ = std::fs::remove_file(dir.join(name));
        }
        let _ = std::fs::remove_dir(dir);
    }
}
