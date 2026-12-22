# Build the executable and put the Steamworks runtime selected by Cargo beside it.
param([switch]$Release)
$ErrorActionPreference='Stop'
Push-Location $PSScriptRoot
try {
    $flags=@('build','--locked','--bin','dayz-launcher-rs','--message-format=json-render-diagnostics')
    if($Release){$flags+='--release'}
    $dll=$null
    $binary=$null
    & cargo @flags | ForEach-Object {
        $line=$_|ConvertFrom-Json
        if($line.reason -eq 'build-script-executed' -and $line.package_id -match 'steamworks-sys'){$dll=Join-Path $line.out_dir 'steam_api64.dll'}
        if($line.reason -eq 'compiler-artifact' -and $line.target.name -eq 'dayz-launcher-rs' -and $line.executable){$binary=$line.executable}
    }
    if($LASTEXITCODE -ne 0 -or !$binary -or !$dll -or !(Test-Path -LiteralPath $dll)){throw 'Build or Steam runtime discovery failed.'}
    $destination=Join-Path (Split-Path $binary -Parent) 'steam_api64.dll'
    if(!(Test-Path -LiteralPath $destination) -or (Get-FileHash $destination).Hash -ne (Get-FileHash $dll).Hash){
        Copy-Item -LiteralPath $dll -Destination $destination -Force
    }
    Write-Output $binary
    Write-Output $destination
} finally {Pop-Location}
