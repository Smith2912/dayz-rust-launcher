# Optional Profile-Guided Optimization (PGO) build helper for Windows MSVC.
# Requires `llvm-tools` rustup component (`rustup component add llvm-tools`).
param(
    [switch]$MergeOnly
)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $profDir = Join-Path $PWD 'target\pgo-data'
    $merged = Join-Path $profDir 'merged.profdata'
    $sysroot = (rustc --print sysroot).Trim()
    $llvmProfdata = Get-ChildItem -Path $sysroot -Recurse -Filter 'llvm-profdata.exe' -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
    if (-not $llvmProfdata) {
        throw "llvm-profdata.exe not found under $sysroot. Run: rustup component add llvm-tools"
    }

    if (-not $MergeOnly) {
        if (Test-Path $profDir) { Remove-Item -Recurse -Force $profDir }
        New-Item -ItemType Directory -Path $profDir -Force | Out-Null
        $env:RUSTFLAGS = "-Cprofile-generate=$profDir"
        Write-Host "Building instrumented release binary..."
        powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1 -Release
        if ($LASTEXITCODE -ne 0) { throw "Instrumented build failed." }
        Remove-Item Env:RUSTFLAGS
        Write-Host "Run workloads now (startup, Servers refresh, mod verification), then re-run with -MergeOnly."
        return
    }

    $files = Get-ChildItem -Path $profDir -Filter '*.profraw'
    if (-not $files) { throw "No .profraw files in $profDir" }
    & $llvmProfdata merge -o $merged @($files.FullName)
    if ($LASTEXITCODE -ne 0) { throw "llvm-profdata merge failed." }
    $env:RUSTFLAGS = "-Cprofile-use=$merged -Cllvm-args=-pgo-warn-missing-function=false"
    Write-Host "Building PGO-optimized release binary..."
    powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1 -Release
    if ($LASTEXITCODE -ne 0) { throw "PGO build failed." }
    Remove-Item Env:RUSTFLAGS
    Write-Host "Done: target\release\dayz-launcher-rs.exe"
} finally {
    Pop-Location
}
