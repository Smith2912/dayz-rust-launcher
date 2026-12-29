# Generate the client Workshop list in the server's actual -mod order.
# Run from the server root for relative paths. Never include -serverMod.
[CmdletBinding(DefaultParameterSetName='Folders')]
param(
    [Parameter(Mandatory)][ipaddress]$ServerIp,
    [Parameter(Mandatory)][ValidateRange(1,65535)][int]$GamePort,
    [Parameter(Mandatory)][ValidateRange(1,65535)][int]$QueryPort,
    [Parameter(Mandatory,ParameterSetName='Folders')][string]$Mod,
    [Parameter(Mandatory,ParameterSetName='Ids')][string]$IdFile,
    [Parameter(Mandatory)][string]$OutputFile,
    [ValidateRange(1,168)][int]$ValidHours=24,
    [string]$Tagline='',
    [string]$Discord='',
    [string]$Website='',
    [string]$WipeSchedule='',
    [string]$LastWipe='',
    [string]$NextWipe='',
    [string[]]$Rules=@()
)
$ErrorActionPreference='Stop'
if ($ServerIp.AddressFamily -ne [Net.Sockets.AddressFamily]::InterNetwork) {throw 'Expected an IPv4 address.'}
if ($Discord -and $Discord -notmatch '^https://(discord\.gg/|discord(app)?\.com/invite/)[^\s]+$') {
    throw 'Discord URL must use https://discord.gg/ or https://discord.com/invite/.'
}
if ($Website -and $Website -notmatch '^https://[^\s]+$') {
    throw 'Website URL must use https://.'
}
$ids=[Collections.Generic.List[UInt64]]::new()
$seen=[Collections.Generic.HashSet[UInt64]]::new()
function Add-ClientWorkshopItem([string]$Number) {
    [UInt64]$value=0
    if ($Number -notmatch '^[0-9]+$' -or ![UInt64]::TryParse($Number,[ref]$value) -or $value -eq 0 -or $value -eq [UInt64]::MaxValue) {
        throw "Invalid Workshop ID $Number"
    }
    if (!$seen.Add($value)) {throw "Duplicate Workshop ID $value"}
    $ids.Add($value)
}
if ($PSCmdlet.ParameterSetName -eq 'Ids') {
    $inputText=Get-Content -Raw -LiteralPath $IdFile -Encoding UTF8
    foreach($token in ($inputText -split '[,;\s]+')) {
        if ($token) {Add-ClientWorkshopItem ($token -replace '^steam:','')}
    }
} else {
    foreach($entry in ($Mod.Trim().TrimEnd(';') -split ';')){
        $folder=$entry.Trim().Trim('"')
        if (!$folder){throw 'Empty mod path.'}
        $meta=Get-Content -Raw -LiteralPath (Join-Path $folder 'meta.cpp') -Encoding UTF8
        $matchesFound=[regex]::Matches($meta,'(?im)^\s*publishedid\s*=\s*"?([0-9]+)"?\s*;')
        if ($matchesFound.Count -ne 1){throw "No unique publishedid in $folder"}
        Add-ClientWorkshopItem $matchesFound[0].Groups[1].Value
    }
}
if (!$ids.Count) {throw 'No client mods supplied.'}
$now=[DateTimeOffset]::UtcNow
$server="{0}:{1}" -f $ServerIp,$GamePort
$payloadObj=[ordered]@{
    schema=1
    server=$server
    queryPort=$QueryPort
    generatedAt=$now.ToUnixTimeSeconds()
    expiresAt=$now.AddHours($ValidHours).ToUnixTimeSeconds()
    mods=$ids.ToArray()
}
$card=[ordered]@{}
if ($Tagline.Trim()) { $card.tagline=$Tagline.Trim() }
if ($Discord.Trim()) { $card.discord=$Discord.Trim() }
if ($Website.Trim()) { $card.website=$Website.Trim() }
if ($WipeSchedule.Trim()) { $card.wipeSchedule=$WipeSchedule.Trim() }
if ($LastWipe.Trim()) { $card.lastWipe=$LastWipe.Trim() }
if ($NextWipe.Trim()) { $card.nextWipe=$NextWipe.Trim() }
$cleanRules=@($Rules | ForEach-Object { $_.Trim() } | Where-Object { $_ })
if ($cleanRules.Count -gt 0) {
    if ($cleanRules.Count -gt 8) { throw 'At most 8 rules entries are supported.' }
    $card.rules=$cleanRules
}
if ($card.Count -gt 0) { $payloadObj.card=$card }
$payload=$payloadObj | ConvertTo-Json -Depth 4 -Compress
if ($payload.Length -gt 16MB){throw 'Manifest exceeds 16 MiB.'}
$target=$ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputFile)
if ([IO.Path]::GetExtension($target) -ne '.json'){throw 'Choose a .json output file.'}
if ([IO.File]::Exists($target)) {
    $old=Get-Content -LiteralPath $target -Encoding UTF8 -Raw | ConvertFrom-Json
    if ($old.schema -ne 1 -or $old.server -ne $server -or $old.queryPort -ne $QueryPort -or !$old.mods) {throw 'Existing output is not a manifest for this server.'}
}
$tmp=$target+'.'+[guid]::NewGuid().ToString('N')+'.tmp'
try {
    [IO.File]::WriteAllText($tmp,$payload,[Text.UTF8Encoding]::new($false))
    if ([IO.File]::Exists($target)) {
        $backup=$tmp+'.previous'
        [IO.File]::Replace($tmp,$target,$backup)
        Remove-Item -LiteralPath $backup
    }
    else { [IO.File]::Move($tmp,$target) }
} finally {
    if ([IO.File]::Exists($tmp)){Remove-Item -LiteralPath $tmp}
}
Write-Output "Published $($ids.Count) client Workshop IDs for $server to $target"
