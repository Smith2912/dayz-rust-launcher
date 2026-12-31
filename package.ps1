# Package a local Windows build with the matching Steamworks runtime,
# portable ZIP, server tools ZIP, and optional Inno Setup 6 installer.
param([switch]$RequireInstaller)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $products = @(& "$PSScriptRoot\build.ps1" -Release)
    if ($products.Count -ne 2) { throw "Expected an executable and the Steam runtime." }

    $cargoToml = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'Cargo.toml') -Raw
    if ($cargoToml -notmatch '(?m)^\s*version\s*=\s*"([^"]+)"') {
        throw "Could not determine version from Cargo.toml."
    }
    $appVersion = $matches[1]

    $dest = Join-Path $PSScriptRoot 'dist\DayZLauncher-Rust'
    New-Item -Path $dest -ItemType Directory -Force | Out-Null
    $inputs = $products + @('README.md', 'LICENSE-APACHE', 'LICENSE-MIT', 'SECURITY.md')
    foreach ($file in $inputs) {
        $out = Join-Path $dest (Split-Path $file -Leaf)
        Copy-Item -LiteralPath $file -Destination $out -Force
        if ((Get-FileHash $out).Hash -ne (Get-FileHash $file).Hash) {
            throw "Package file mismatch for $file"
        }
    }
    $files = $inputs | ForEach-Object { Join-Path $dest (Split-Path $_ -Leaf) }
    $manifest = Join-Path $dest 'SHA256SUMS.txt'
    $files | ForEach-Object { "$((Get-FileHash $_).Hash)  $(Split-Path $_ -Leaf)" } | Set-Content -LiteralPath $manifest -Encoding ASCII

    $archive = Join-Path $PSScriptRoot 'dist\DayZLauncher-Rust.zip'
    Compress-Archive -LiteralPath ($files + @($manifest)) -DestinationPath $archive -Force
    $tools = Join-Path $PSScriptRoot 'dist\DayZLauncher-ServerTools.zip'
    Compress-Archive -LiteralPath @('Publish-DayZMods.ps1', 'SERVER-MANIFEST.md', 'LICENSE-APACHE', 'LICENSE-MIT') -DestinationPath $tools -Force

    $outputs = @($archive, $tools)

    # Locate Inno Setup 6 compiler (ISCC.exe) to build the dummy-proof setup EXE.
    $isccCandidates = @()
    if ($env:ISCC_EXE) { $isccCandidates += $env:ISCC_EXE }
    $isccCmd = Get-Command iscc -ErrorAction SilentlyContinue
    if ($isccCmd) { $isccCandidates += $isccCmd.Source }
    if ($env:LOCALAPPDATA) { $isccCandidates += (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe') }
    $isccCandidates += 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe'
    $isccCandidates += 'C:\Program Files\Inno Setup 6\ISCC.exe'
    $iscc = $isccCandidates | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1

    if ($iscc) {
        function Get-BuildAssetsDir {
            $outDir = $null
            & cargo build --locked --release --bin dayz-launcher-rs --message-format=json | ForEach-Object {
                $line = $_ | ConvertFrom-Json
                if ($line.reason -eq 'build-script-executed' -and $line.package_id -match 'dayz-launcher-rs') {
                    $outDir = $line.out_dir
                }
            }
            if ($LASTEXITCODE -ne 0) {
                throw "Cargo build metadata query failed (exit $LASTEXITCODE)."
            }
            return $outDir
        }

        function Test-InstallerAssets([string]$Dir) {
            return $Dir -and
                (Test-Path -LiteralPath (Join-Path $Dir 'launcher.ico')) -and
                (Test-Path -LiteralPath (Join-Path $Dir 'wizard_banner.bmp')) -and
                (Test-Path -LiteralPath (Join-Path $Dir 'wizard_small.bmp'))
        }

        $assetsDir = Get-BuildAssetsDir
        if (-not (Test-InstallerAssets $assetsDir)) {
            Write-Warning "Installer assets missing in '$assetsDir'; touching build.rs to regenerate."
            (Get-Item -LiteralPath (Join-Path $PSScriptRoot 'build.rs')).LastWriteTimeUtc = [DateTime]::UtcNow
            $assetsDir = Get-BuildAssetsDir
        }
        if (-not (Test-InstallerAssets $assetsDir)) {
            $listing = if ($assetsDir -and (Test-Path -LiteralPath $assetsDir)) {
                (Get-ChildItem -LiteralPath $assetsDir | Select-Object -ExpandProperty Name) -join ', '
            } else {
                '<missing directory>'
            }
            throw "Could not locate build.rs installer assets (launcher.ico, wizard_banner.bmp, wizard_small.bmp) in '$assetsDir' (contents: $listing)."
        }

        $issPath = Join-Path $PSScriptRoot 'installer\DayZLauncher.iss'
        $distDir = Join-Path $PSScriptRoot 'dist'
        $setupExe = Join-Path $distDir 'DayZLauncher-Rust-Setup.exe'
        if (Test-Path -LiteralPath $setupExe) {
            Remove-Item -LiteralPath $setupExe -Force
        }
        & $iscc `
            "/DAppVersion=$appVersion" `
            "/DStageDir=$dest" `
            "/DAssetsDir=$assetsDir" `
            "/DOutputDir=$distDir" `
            $issPath
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $setupExe)) {
            throw "Inno Setup compilation failed (exit $LASTEXITCODE)."
        }
        $outputs = @($setupExe) + $outputs
    } elseif ($RequireInstaller) {
        throw "Inno Setup 6 (ISCC.exe) not found, and -RequireInstaller was specified."
    } else {
        Write-Warning "Inno Setup 6 (ISCC.exe) not found; skipping DayZLauncher-Rust-Setup.exe."
    }

    $sums = Join-Path $PSScriptRoot 'dist\SHA256SUMS.txt'
    $outputs | ForEach-Object { "$((Get-FileHash $_).Hash)  $(Split-Path $_ -Leaf)" } | Set-Content -LiteralPath $sums -Encoding ASCII
    Get-Item ($outputs + @($sums)) | Select-Object FullName, Length
} finally { Pop-Location }
