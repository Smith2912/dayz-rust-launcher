//! Verified automatic self-updater backed by GitHub Releases.
//! Checks GitHub in the background (when auto-update is enabled) or on demand,
//! streams the matching installer or portable ZIP, verifies SHA-256 against
//! `SHA256SUMS.txt` via `ring::digest::SHA256`, and applies cleanly on idle
//! countdown or launcher exit.
use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const LATEST_API_URL: &str =
    "https://api.github.com/repos/Smith2912/dayz-rust-launcher/releases/latest";
pub const ALLOWED_URL_PREFIX: &str = "https://github.com/Smith2912/dayz-rust-launcher/releases/";
pub const ALLOWED_DOWNLOAD_PREFIX: &str =
    "https://github.com/Smith2912/dayz-rust-launcher/releases/download/";
pub const SETUP_ASSET_NAME: &str = "DayZLauncher-Rust-Setup.exe";
pub const PORTABLE_ASSET_NAME: &str = "DayZLauncher-Rust.zip";
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";
const UNINSTALL_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{8E9A7D6B-2F41-4A1E-9B0C-54E3C92D1A77}_is1";

const MAX_API_BYTES: u64 = 256 * 1024;
const MAX_CHECKSUMS_BYTES: u64 = 32 * 1024;
const MAX_ASSET_BYTES: u64 = 64 * 1024 * 1024;
const ATTEMPT_COOLDOWN_SECS: u64 = 15 * 60;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const PORTABLE_UPDATER_SCRIPT: &str = r#"param(
    [Parameter(Mandatory=$true)][string]$ZipPath,
    [Parameter(Mandatory=$true)][string]$TargetDir,
    [Parameter(Mandatory=$true)][string]$ExpectedSha256,
    [Parameter(Mandatory=$true)][int]$ParentPid,
    [switch]$Relaunch
)
$ErrorActionPreference = 'Stop'
function Get-Sha256Hex([string]$Path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $stream = [System.IO.File]::OpenRead($Path)
    try {
        $bytes = $sha.ComputeHash($stream)
        return [System.BitConverter]::ToString($bytes).Replace('-', '').ToLowerInvariant()
    } finally {
        $stream.Dispose()
        $sha.Dispose()
    }
}
if ($ParentPid -gt 0) {
    Wait-Process -Id $ParentPid -Timeout 20 -ErrorAction SilentlyContinue
}
$zipHash = Get-Sha256Hex $ZipPath
if ($zipHash -ne $ExpectedSha256.ToLowerInvariant()) {
    exit 2
}
$stageParent = Split-Path -Parent $ZipPath
$extractDir = Join-Path $stageParent ("extract-" + [guid]::NewGuid().ToString("N"))
$exePath = Join-Path $TargetDir 'dayz-launcher-rs.exe'
$oldExePath = Join-Path $TargetDir 'dayz-launcher-rs.exe.old'
try {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::ExtractToDirectory($ZipPath, $extractDir)
    $sumsPath = Join-Path $extractDir 'SHA256SUMS.txt'
    if (-not (Test-Path -LiteralPath $sumsPath)) {
        throw "Missing SHA256SUMS.txt inside update ZIP"
    }
    foreach ($line in Get-Content -LiteralPath $sumsPath) {
        $trimmed = $line.Trim()
        if (-not $trimmed) { continue }
        if ($trimmed -match '^([0-9A-Fa-f]{64})\s+\*?(.+)$') {
            $exp = $matches[1].ToLowerInvariant()
            $name = $matches[2].Trim()
            $candidate = Join-Path $extractDir $name
            if (-not (Test-Path -LiteralPath $candidate)) {
                throw "Missing extracted file: $name"
            }
            $got = Get-Sha256Hex $candidate
            if ($got -ne $exp) {
                throw "SHA-256 mismatch for extracted file: $name"
            }
        }
    }
    $newExe = Join-Path $extractDir 'dayz-launcher-rs.exe'
    if (-not (Test-Path -LiteralPath $newExe)) {
        throw "Missing dayz-launcher-rs.exe inside update ZIP"
    }
    if (Test-Path -LiteralPath $oldExePath) {
        Remove-Item -LiteralPath $oldExePath -Force -ErrorAction SilentlyContinue
    }
    $moved = $false
    if (Test-Path -LiteralPath $exePath) {
        for ($i = 0; $i -lt 20; $i++) {
            try {
                Move-Item -LiteralPath $exePath -Destination $oldExePath -Force
                $moved = $true
                break
            } catch {
                Start-Sleep -Milliseconds 250
            }
        }
        if (-not $moved) {
            throw "Could not replace running dayz-launcher-rs.exe"
        }
    }
    try {
        foreach ($item in Get-ChildItem -LiteralPath $extractDir -File) {
            $dest = Join-Path $TargetDir $item.Name
            Copy-Item -LiteralPath $item.FullName -Destination $dest -Force
        }
    } catch {
        if ($moved -and (Test-Path -LiteralPath $oldExePath)) {
            Move-Item -LiteralPath $oldExePath -Destination $exePath -Force -ErrorAction SilentlyContinue
        }
        throw
    }
    if ($Relaunch) {
        Start-Process -FilePath $exePath -WorkingDirectory $TargetDir
    }
} finally {
    if (Test-Path -LiteralPath $extractDir) {
        Remove-Item -LiteralPath $extractDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let s = raw.trim().trim_start_matches(['v', 'V']);
    let (core, prerelease) = match s.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p.to_owned())),
        Some((_, _)) => return None,
        None => (s, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

pub fn is_valid_release_url(url: &str) -> bool {
    url.len() <= 256
        && url.starts_with(ALLOWED_URL_PREFIX)
        && !url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
}

pub fn is_valid_asset_url(url: &str) -> bool {
    url.len() <= 512
        && url.starts_with(ALLOWED_DOWNLOAD_PREFIX)
        && !url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
}

pub fn is_allowed_final_download_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    lower == "github.com" || lower.ends_with(".githubusercontent.com")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallKind {
    Installer,
    Portable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReleaseAssets {
    pub setup_url: Option<String>,
    pub setup_size: u64,
    pub portable_url: Option<String>,
    pub portable_size: u64,
    pub checksums_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate {
        current: String,
        latest: String,
    },
    Available {
        current: String,
        latest: String,
        url: String,
        assets: ReleaseAssets,
    },
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedUpdate {
    pub version: String,
    pub release_url: String,
    pub kind: InstallKind,
    pub asset_path: PathBuf,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateEvent {
    Checked {
        result: UpdateCheck,
        manual: bool,
    },
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    Verifying {
        version: String,
    },
    Ready {
        staged: StagedUpdate,
        manual: bool,
        recent_failed_attempt: bool,
    },
    Failed {
        version: String,
        error: String,
        release_url: String,
        manual: bool,
    },
}

#[derive(serde::Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(serde::Deserialize)]
struct LatestRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct UpdateAttempt {
    version: String,
    unix_secs: u64,
}

fn norm_dir_str(p: &Path) -> String {
    p.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

pub fn detect_install_kind_for(exe_path: &Path) -> InstallKind {
    if let Some(parent) = exe_path.parent() {
        if parent.join("unins000.exe").is_file() {
            return InstallKind::Installer;
        }
        let parent_norm = norm_dir_str(parent);
        if let Ok(key) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey(UNINSTALL_SUBKEY)
        {
            if let Ok(loc) = key.get_value::<String, _>("InstallLocation") {
                if !loc.trim().is_empty() && norm_dir_str(Path::new(loc.trim())) == parent_norm {
                    return InstallKind::Installer;
                }
            }
        }
    }
    InstallKind::Portable
}

pub fn is_dev_checkout_exe(exe_path: &Path) -> bool {
    if cfg!(debug_assertions) {
        return true;
    }
    if std::env::var_os("DAYZ_LAUNCHER_DISABLE_AUTO_UPDATE")
        .and_then(|v| v.into_string().ok())
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return true;
    }
    let norm = norm_dir_str(exe_path);
    norm.contains(r"\target\debug\") || norm.contains(r"\target\release\")
}

pub fn is_current_exe_dev_build() -> bool {
    std::env::current_exe()
        .map(|p| is_dev_checkout_exe(&p))
        .unwrap_or(true)
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".dayz-upd-probe-{}", std::process::id()));
    match File::create(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(probe);
            true
        }
        Err(_) => false,
    }
}

pub fn updates_root_dir() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("dayz-launcher-rs")
            .join("updates"),
    )
}

pub fn parse_sha256sums(text: &str, filename: &str) -> Option<String> {
    for raw_line in text.trim_start_matches('\u{feff}').lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let hash = parts.next()?.trim();
        let rest = parts.next()?.trim().trim_start_matches('*').trim();
        if rest.eq_ignore_ascii_case(filename)
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn to_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    Ok(to_hex_lower(ctx.finish().as_ref()))
}

pub fn check_latest(current: &str) -> UpdateCheck {
    let Some(cur_ver) = parse_semver(current) else {
        return UpdateCheck::Error("Invalid local version".into());
    };
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .build();
    let resp = match agent
        .get(LATEST_API_URL)
        .set("User-Agent", &format!("dayz-launcher-rs/{current}"))
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(r) => r,
        Err(e) => return UpdateCheck::Error(format!("Could not check GitHub: {e}")),
    };
    let mut body = String::new();
    if resp
        .into_reader()
        .take(MAX_API_BYTES)
        .read_to_string(&mut body)
        .is_err()
    {
        return UpdateCheck::Error("Could not read GitHub release response".into());
    }
    let release: LatestRelease = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(_) => return UpdateCheck::Error("Unexpected GitHub release format".into()),
    };
    let Some(lat_ver) = parse_semver(&release.tag_name) else {
        return UpdateCheck::Error("Unrecognized latest release version".into());
    };
    if !is_valid_release_url(&release.html_url) {
        return UpdateCheck::Error("Rejected unexpected release URL".into());
    }
    let latest_clean = release
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_owned();
    if release.draft || release.prerelease || lat_ver.prerelease.is_some() {
        return UpdateCheck::UpToDate {
            current: current.to_owned(),
            latest: current.to_owned(),
        };
    }
    let mut assets = ReleaseAssets::default();
    for asset in release.assets {
        if !is_valid_asset_url(&asset.browser_download_url) || asset.size > MAX_ASSET_BYTES {
            continue;
        }
        if asset.name.eq_ignore_ascii_case(SETUP_ASSET_NAME) {
            assets.setup_url = Some(asset.browser_download_url);
            assets.setup_size = asset.size;
        } else if asset.name.eq_ignore_ascii_case(PORTABLE_ASSET_NAME) {
            assets.portable_url = Some(asset.browser_download_url);
            assets.portable_size = asset.size;
        } else if asset.name.eq_ignore_ascii_case(CHECKSUMS_ASSET_NAME) {
            assets.checksums_url = Some(asset.browser_download_url);
        }
    }
    if lat_ver > cur_ver {
        UpdateCheck::Available {
            current: current.to_owned(),
            latest: latest_clean,
            url: release.html_url,
            assets,
        }
    } else {
        UpdateCheck::UpToDate {
            current: current.to_owned(),
            latest: latest_clean,
        }
    }
}

pub fn stage_release_update<F>(
    version: &str,
    release_url: &str,
    assets: &ReleaseAssets,
    current_exe: &Path,
    updates_root: &Path,
    mut on_progress: F,
) -> Result<StagedUpdate, String>
where
    F: FnMut(u64, u64),
{
    let Some(parsed_ver) = parse_semver(version) else {
        return Err("Invalid update version string".into());
    };
    if parsed_ver.prerelease.is_some() {
        return Err("Refusing to stage prerelease update".into());
    }
    let clean_ver = format!("{}.{}.{}", parsed_ver.major, parsed_ver.minor, parsed_ver.patch);
    if !is_valid_release_url(release_url) {
        return Err("Rejected unexpected release URL".into());
    }

    let detected = detect_install_kind_for(current_exe);
    let (kind, asset_name, asset_url, declared_size) = if detected == InstallKind::Portable
        && current_exe.parent().is_some_and(is_dir_writable)
        && assets.portable_url.is_some()
    {
        (
            InstallKind::Portable,
            PORTABLE_ASSET_NAME,
            assets.portable_url.as_deref().unwrap(),
            assets.portable_size,
        )
    } else if let Some(url) = assets.setup_url.as_deref() {
        (InstallKind::Installer, SETUP_ASSET_NAME, url, assets.setup_size)
    } else {
        return Err("Release is missing downloadable Windows assets".into());
    };

    if !is_valid_asset_url(asset_url) {
        return Err("Rejected unexpected asset download URL".into());
    }
    let Some(checksums_url) = assets.checksums_url.as_deref() else {
        return Err("Release is missing SHA256SUMS.txt".into());
    };
    if !is_valid_asset_url(checksums_url) {
        return Err("Rejected unexpected checksums URL".into());
    }

    let sums_agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(20))
        .build();
    let sums_resp = sums_agent
        .get(checksums_url)
        .set("User-Agent", &format!("dayz-launcher-rs/{clean_ver}"))
        .call()
        .map_err(|e| format!("Could not download checksums: {e}"))?;
    if !is_allowed_final_download_url(sums_resp.get_url()) {
        return Err("Rejected checksums redirect destination".into());
    }
    let mut sums_text = String::new();
    sums_resp
        .into_reader()
        .take(MAX_CHECKSUMS_BYTES)
        .read_to_string(&mut sums_text)
        .map_err(|e| format!("Could not read checksums: {e}"))?;
    let expected_sha = parse_sha256sums(&sums_text, asset_name)
        .ok_or_else(|| format!("SHA256SUMS.txt is missing an entry for {asset_name}"))?;

    let stage_dir = updates_root.join(format!("v{clean_ver}"));
    fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("Could not create update folder: {e}"))?;
    let asset_path = stage_dir.join(asset_name);

    if asset_path.is_file()
        && sha256_file(&asset_path).ok().as_deref() == Some(expected_sha.as_str())
    {
        return Ok(StagedUpdate {
            version: clean_ver,
            release_url: release_url.to_owned(),
            kind,
            asset_path,
            sha256: expected_sha,
        });
    }

    let dl_agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .build();
    let resp = dl_agent
        .get(asset_url)
        .set("User-Agent", &format!("dayz-launcher-rs/{clean_ver}"))
        .call()
        .map_err(|e| format!("Could not download update: {e}"))?;
    if !is_allowed_final_download_url(resp.get_url()) {
        return Err("Rejected update redirect destination".into());
    }
    let content_len = resp
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(declared_size);
    if content_len > MAX_ASSET_BYTES {
        return Err("Update archive exceeds maximum allowed size".into());
    }

    let part_path = stage_dir.join(format!("{asset_name}.part"));
    let mut out = File::create(&part_path)
        .map_err(|e| format!("Could not create temporary update file: {e}"))?;
    let mut reader = resp.into_reader();
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 64 * 1024];
    let mut downloaded = 0u64;
    let mut last_report = Instant::now();
    let mut last_reported_bytes = 0u64;
    on_progress(0, content_len);
    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("Update download interrupted: {e}")
        })?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > MAX_ASSET_BYTES {
            drop(out);
            let _ = fs::remove_file(&part_path);
            return Err("Update archive exceeded maximum allowed size".into());
        }
        ctx.update(&buf[..n]);
        if let Err(e) = out.write_all(&buf[..n]) {
            drop(out);
            let _ = fs::remove_file(&part_path);
            return Err(format!("Could not write update file: {e}"));
        }
        if downloaded.saturating_sub(last_reported_bytes) >= 128 * 1024
            || last_report.elapsed() >= Duration::from_millis(150)
        {
            on_progress(downloaded, content_len);
            last_reported_bytes = downloaded;
            last_report = Instant::now();
        }
    }
    if let Err(e) = out.flush() {
        drop(out);
        let _ = fs::remove_file(&part_path);
        return Err(format!("Could not finalize update file: {e}"));
    }
    drop(out);
    on_progress(downloaded, content_len.max(downloaded));

    let got_sha = to_hex_lower(ctx.finish().as_ref());
    if got_sha != expected_sha {
        let _ = fs::remove_file(&part_path);
        return Err("Update failed SHA-256 verification".into());
    }

    let _ = fs::remove_file(&asset_path);
    fs::rename(&part_path, &asset_path)
        .map_err(|e| format!("Could not move verified update into place: {e}"))?;

    Ok(StagedUpdate {
        version: clean_ver,
        release_url: release_url.to_owned(),
        kind,
        asset_path,
        sha256: expected_sha,
    })
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn had_recent_failed_attempt(updates_root: &Path, version: &str) -> bool {
    let path = updates_root.join("attempt.json");
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let Ok(attempt) = serde_json::from_slice::<UpdateAttempt>(&bytes) else {
        return false;
    };
    let (Some(a), Some(b)) = (parse_semver(&attempt.version), parse_semver(version)) else {
        return false;
    };
    a == b && now_unix_secs().saturating_sub(attempt.unix_secs) < ATTEMPT_COOLDOWN_SECS
}

fn record_install_attempt(updates_root: &Path, version: &str) {
    let _ = fs::create_dir_all(updates_root);
    let path = updates_root.join("attempt.json");
    let tmp = updates_root.join("attempt.json.tmp");
    let attempt = UpdateAttempt {
        version: version.to_owned(),
        unix_secs: now_unix_secs(),
    };
    if let Ok(bytes) = serde_json::to_vec(&attempt) {
        if fs::write(&tmp, bytes).is_ok() {
            let _ = fs::rename(&tmp, &path);
        }
    }
}

pub fn cleanup_old_updates_in(updates_root: &Path, exe_dir: Option<&Path>, current_version: &str) {
    if let Some(dir) = exe_dir {
        let old = dir.join("dayz-launcher-rs.exe.old");
        if old.is_file() {
            let _ = fs::remove_file(old);
        }
    }
    let Some(cur_ver) = parse_semver(current_version) else {
        return;
    };
    if let Ok(entries) = fs::read_dir(updates_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if let Some(ver_str) = name.strip_prefix('v') {
                if let Some(ver) = parse_semver(ver_str) {
                    if ver <= cur_ver {
                        let _ = fs::remove_dir_all(&path);
                    }
                }
            }
        }
    }
    let attempt_path = updates_root.join("attempt.json");
    if let Ok(bytes) = fs::read(&attempt_path) {
        if let Ok(attempt) = serde_json::from_slice::<UpdateAttempt>(&bytes) {
            if parse_semver(&attempt.version).is_some_and(|v| v <= cur_ver) {
                let _ = fs::remove_file(&attempt_path);
            }
        }
    }
}

pub fn cleanup_old_updates(current_version: &str) {
    let Some(root) = updates_root_dir() else {
        return;
    };
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    cleanup_old_updates_in(&root, exe_dir.as_deref(), current_version);
}

pub fn apply_staged_update(
    staged: &StagedUpdate,
    relaunch: bool,
    updates_root: &Path,
    current_exe: &Path,
) -> Result<(), String> {
    let actual_sha = sha256_file(&staged.asset_path)
        .map_err(|e| format!("Could not read staged update file: {e}"))?;
    if actual_sha != staged.sha256.to_ascii_lowercase() {
        return Err("Staged update failed final SHA-256 verification".into());
    }
    record_install_attempt(updates_root, &staged.version);

    match staged.kind {
        InstallKind::Installer => {
            let mut cmd = Command::new(&staged.asset_path);
            cmd.args([
                "/VERYSILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/SP-",
                "/CLOSEAPPLICATIONS",
                "/FORCECLOSEAPPLICATIONS",
            ]);
            if relaunch {
                cmd.arg("/RELAUNCH");
            }
            cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
            cmd.spawn()
                .map_err(|e| format!("Could not start installer update: {e}"))?;
            Ok(())
        }
        InstallKind::Portable => {
            let target_dir = current_exe
                .parent()
                .ok_or_else(|| "Could not determine launcher directory".to_owned())?;
            let script_dir = staged
                .asset_path
                .parent()
                .ok_or_else(|| "Invalid staged update path".to_owned())?;
            let script_path = script_dir.join("apply-portable.ps1");
            fs::write(&script_path, PORTABLE_UPDATER_SCRIPT)
                .map_err(|e| format!("Could not write portable updater script: {e}"))?;
            let mut cmd = Command::new("powershell.exe");
            cmd.env_remove("PSModulePath")
                .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script_path)
            .arg("-ZipPath")
            .arg(&staged.asset_path)
            .arg("-TargetDir")
            .arg(target_dir)
            .arg("-ExpectedSha256")
            .arg(&staged.sha256)
            .arg("-ParentPid")
            .arg(std::process::id().to_string());
            if relaunch {
                cmd.arg("-Relaunch");
            }
            cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
            cmd.spawn()
                .map_err(|e| format!("Could not start portable updater: {e}"))?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_ordering() {
        let a = parse_semver("v1.0.0-rc.1").expect("rc");
        let b = parse_semver("1.0.0").expect("stable");
        let c = parse_semver("V1.0.1").expect("patch");
        let d = parse_semver("1.1.0").expect("minor");
        assert!(a < b);
        assert!(b < c);
        assert!(c < d);
        assert_eq!(parse_semver("1.0"), None);
        assert_eq!(parse_semver("1.0.0.1"), None);
        assert_eq!(parse_semver("1.0.0-"), None);
    }

    #[test]
    fn validates_release_urls() {
        assert!(is_valid_release_url(
            "https://github.com/Smith2912/dayz-rust-launcher/releases/tag/v1.0.0"
        ));
        assert!(!is_valid_release_url(
            "http://github.com/Smith2912/dayz-rust-launcher/releases/tag/v1.0.0"
        ));
        assert!(!is_valid_release_url(
            "https://evil.example/releases/tag/v1.0.0"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/Smith2912/dayz-rust-launcher/releases/tag/v1.0.0 foo"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/Smith2912/dayz-rust-launcher/releases/tag/v1.0.0\n"
        ));
    }

    #[test]
    fn validates_asset_and_final_download_urls() {
        assert!(is_valid_asset_url(
            "https://github.com/Smith2912/dayz-rust-launcher/releases/download/v1.0.3/DayZLauncher-Rust-Setup.exe"
        ));
        assert!(!is_valid_asset_url(
            "https://github.com/Smith2912/dayz-rust-launcher/releases/tag/v1.0.3"
        ));
        assert!(!is_valid_asset_url(
            "https://evil.example/Smith2912/dayz-rust-launcher/releases/download/v1.0.3/x.exe"
        ));
        assert!(is_allowed_final_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/12345"
        ));
        assert!(is_allowed_final_download_url(
            "https://github.com/Smith2912/dayz-rust-launcher/releases/download/v1.0.3/a.zip"
        ));
        assert!(!is_allowed_final_download_url(
            "http://objects.githubusercontent.com/a"
        ));
        assert!(!is_allowed_final_download_url(
            "https://evilgithubusercontent.com/a"
        ));
    }

    #[test]
    fn parses_sha256sums_with_bom_and_asterisk() {
        let hash = "646BDC307EA1B079F7A00A473F4C9C5383D143F8BF4988BADC8C6796F4C79A91";
        let text = format!(
            "\u{feff}{hash}  *DayZLauncher-Rust-Setup.exe\r\nnot-a-hash  other.zip\r\n"
        );
        assert_eq!(
            parse_sha256sums(&text, "dayzlauncher-rust-setup.exe"),
            Some(hash.to_ascii_lowercase())
        );
        assert_eq!(parse_sha256sums(&text, "missing.zip"), None);
    }

    #[test]
    fn sha256_file_matches_known_vector() {
        let path = std::env::temp_dir().join(format!("dayz-upd-sha-{}.bin", std::process::id()));
        fs::write(&path, b"abc").unwrap();
        assert_eq!(
            sha256_file(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn detects_installer_vs_portable_install_kind() {
        let root = std::env::temp_dir().join(format!("dayz-upd-kind-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let inst_dir = root.join("installed");
        let port_dir = root.join("portable");
        fs::create_dir_all(&inst_dir).unwrap();
        fs::create_dir_all(&port_dir).unwrap();
        fs::write(inst_dir.join("unins000.exe"), b"stub").unwrap();
        assert_eq!(
            detect_install_kind_for(&inst_dir.join("dayz-launcher-rs.exe")),
            InstallKind::Installer
        );
        assert_eq!(
            detect_install_kind_for(&port_dir.join("dayz-launcher-rs.exe")),
            InstallKind::Portable
        );
        assert!(is_dev_checkout_exe(Path::new(
            r"C:\repo\target\release\dayz-launcher-rs.exe"
        )));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cleanup_removes_older_or_equal_versions_and_preserves_newer() {
        let root = std::env::temp_dir().join(format!("dayz-upd-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let exe_dir = root.join("exe");
        let upd_dir = root.join("updates");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(upd_dir.join("v1.0.2")).unwrap();
        fs::create_dir_all(upd_dir.join("v1.0.3")).unwrap();
        fs::create_dir_all(upd_dir.join("v1.0.4")).unwrap();
        fs::write(exe_dir.join("dayz-launcher-rs.exe.old"), b"old").unwrap();
        record_install_attempt(&upd_dir, "1.0.3");
        cleanup_old_updates_in(&upd_dir, Some(&exe_dir), "1.0.3");
        assert!(!exe_dir.join("dayz-launcher-rs.exe.old").exists());
        assert!(!upd_dir.join("v1.0.2").exists());
        assert!(!upd_dir.join("v1.0.3").exists());
        assert!(upd_dir.join("v1.0.4").exists());
        assert!(!upd_dir.join("attempt.json").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn attempt_cooldown_prevents_restart_loop() {
        let root = std::env::temp_dir().join(format!("dayz-upd-loop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        assert!(!had_recent_failed_attempt(&root, "1.0.4"));
        record_install_attempt(&root, "1.0.4");
        assert!(had_recent_failed_attempt(&root, "1.0.4"));
        assert!(!had_recent_failed_attempt(&root, "1.0.5"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn portable_updater_script_replaces_verified_files_and_keeps_backup() {
        let root = std::env::temp_dir().join(format!("dayz-upd-port-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let target_dir = root.join("app");
        let src_dir = root.join("pkg");
        let updates_dir = root.join("updates");
        let stage_dir = updates_dir.join("v1.0.4");
        fs::create_dir_all(&target_dir).unwrap();
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&stage_dir).unwrap();

        let old_exe = target_dir.join("dayz-launcher-rs.exe");
        fs::write(&old_exe, b"OLD_BINARY_BYTES").unwrap();

        let new_bytes = b"NEW_VERIFIED_BINARY_BYTES_104";
        fs::write(src_dir.join("dayz-launcher-rs.exe"), new_bytes).unwrap();
        let new_sha = sha256_file(&src_dir.join("dayz-launcher-rs.exe")).unwrap();
        fs::write(
            src_dir.join("SHA256SUMS.txt"),
            format!("{new_sha}  dayz-launcher-rs.exe\r\n"),
        )
        .unwrap();

        let zip_path = stage_dir.join(PORTABLE_ASSET_NAME);
        let status = Command::new("powershell.exe")
            .env_remove("PSModulePath")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::CreateFromDirectory('{}', '{}')",
                src_dir.display(),
                zip_path.display()
            ))
            .status()
            .unwrap();
        assert!(status.success());
        let zip_sha = sha256_file(&zip_path).unwrap();

        // Spawn with a bogus PSModulePath to confirm zero dependency on auto-loaded modules.
        let script_path = stage_dir.join("apply-portable.ps1");
        fs::write(&script_path, PORTABLE_UPDATER_SCRIPT).unwrap();
        let run = Command::new("powershell.exe")
            .env("PSModulePath", r"C:\nonexistent")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script_path)
            .arg("-ZipPath")
            .arg(&zip_path)
            .arg("-TargetDir")
            .arg(&target_dir)
            .arg("-ExpectedSha256")
            .arg(&zip_sha)
            .arg("-ParentPid")
            .arg("0")
            .status()
            .unwrap();
        assert!(run.success());
        assert_eq!(fs::read(&old_exe).unwrap(), new_bytes);
        assert_eq!(
            fs::read(target_dir.join("dayz-launcher-rs.exe.old")).unwrap(),
            b"OLD_BINARY_BYTES"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[ignore = "hits live GitHub Releases API"]
    fn live_github_release_check() {
        match check_latest("1.0.3") {
            UpdateCheck::Available { latest, url, assets, .. } => {
                assert!(is_valid_release_url(&url), "invalid release url: {url}");
                let setup = assets.setup_url.as_deref().expect("setup_url");
                let portable = assets.portable_url.as_deref().expect("portable_url");
                let checksums = assets.checksums_url.as_deref().expect("checksums_url");
                for asset_url in [setup, portable, checksums] {
                    assert!(
                        asset_url.starts_with(ALLOWED_DOWNLOAD_PREFIX)
                            && is_valid_asset_url(asset_url),
                        "invalid asset url: {asset_url}"
                    );
                }
                println!("update available: {latest} ({url})");
            }
            other => panic!("expected UpdateCheck::Available for 1.0.3, got {other:?}"),
        }
        let cur = env!("CARGO_PKG_VERSION");
        match check_latest(cur) {
            UpdateCheck::UpToDate { current, latest } => {
                assert_eq!(current, cur);
                println!("current {cur} is up to date (latest {latest})");
            }
            other => panic!("expected UpdateCheck::UpToDate for {cur}, got {other:?}"),
        }
    }
}
