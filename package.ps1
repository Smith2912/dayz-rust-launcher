# Package a local Windows build with the matching Steamworks runtime.
$ErrorActionPreference='Stop'
Push-Location $PSScriptRoot
try {
    $products = @(& "$PSScriptRoot\build.ps1" -Release)
    if ($products.Count -ne 2) { throw "Expected an executable and the Steam runtime." }
    $dest=Join-Path $PSScriptRoot 'dist\DayZLauncher-Rust'
    New-Item -Path $dest -ItemType Directory -Force | Out-Null
    $inputs=$products + @('README.md','LICENSE-APACHE','LICENSE-MIT','SECURITY.md')
    foreach($file in $inputs){
        $out=Join-Path $dest (Split-Path $file -Leaf)
        Copy-Item -LiteralPath $file -Destination $out -Force
        if((Get-FileHash $out).Hash -ne (Get-FileHash $file).Hash){throw "Package file mismatch for $file"}
    }
    $files=$inputs | ForEach-Object {Join-Path $dest (Split-Path $_ -Leaf)}
    $manifest=Join-Path $dest 'SHA256SUMS.txt'
    $files | ForEach-Object { "$((Get-FileHash $_).Hash)  $(Split-Path $_ -Leaf)" } | Set-Content -LiteralPath $manifest -Encoding ASCII
    $archive=Join-Path $PSScriptRoot 'dist\DayZLauncher-Rust.zip'
    Compress-Archive -LiteralPath ($files+@($manifest)) -DestinationPath $archive -Force
    $tools=Join-Path $PSScriptRoot 'dist\DayZLauncher-ServerTools.zip'
    Compress-Archive -LiteralPath @('Publish-DayZMods.ps1','SERVER-MANIFEST.md','LICENSE-APACHE','LICENSE-MIT') -DestinationPath $tools -Force
    $sums=Join-Path $PSScriptRoot 'dist\SHA256SUMS.txt'
    @($archive,$tools) | ForEach-Object { "$((Get-FileHash $_).Hash)  $(Split-Path $_ -Leaf)" } | Set-Content -LiteralPath $sums -Encoding ASCII
    Get-Item $archive,$tools,$sums | Select-Object FullName,Length
} finally {Pop-Location}
