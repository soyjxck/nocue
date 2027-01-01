# SPDX-License-Identifier: GPL-3.0-or-later
# Collects licence texts for the libraries, embedded modules and font in the installer.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $root
try {
    $json = & cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc
    if ($LASTEXITCODE) { throw 'Could not read the dependencies.' }
    # Only what ends up in the programs, not what helps to build or test them.
    $tree = & cargo tree --locked -p nocue-service -p nocue-app -p nocuectl -p nocue-headset -p nocue-audio -e normal,no-proc-macro --target x86_64-pc-windows-msvc --prefix none --format '{p}'
    if ($LASTEXITCODE) { throw 'Could not read the dependencies.' }
} finally { Pop-Location }
$packages = @{}
foreach ($package in ($json | ConvertFrom-Json).packages) { $packages["$($package.name) v$($package.version)"] = $package }

# "name v1.2.3 (proc-macro)"
$found = @($tree | ForEach-Object { ($_ -split ' \(')[0].Trim() } | Where-Object { $_ } | Sort-Object -Unique | ForEach-Object {
    if (-not $packages.ContainsKey($_)) { throw "Unknown package: $_" }
    $packages[$_]
} | Where-Object { $_.source })

# Many libraries have the very same text. Each is printed once, after the names of all that use it.
$texts = [ordered]@{}
$without = @()
function Add-Text([string]$text, [string]$name) {
    $text = ($text -replace "`r`n?", "`n" -replace "[ `t]+(?=`n)", '').Trim()
    $key = $text -replace '\s+', ' '
    if (-not $texts.Contains($key)) { $texts[$key] = @{ Text = $text; Names = [Collections.Generic.List[string]]::new() } }
    $texts[$key].Names.Add($name)
}
foreach ($package in $found) {
    $name = "$($package.name) $($package.version) ($($package.license))"
    $folder = Split-Path -Parent $package.manifest_path
    $files = @(Get-ChildItem -LiteralPath $folder -File) + @(Get-ChildItem -Path "$folder\LICENSES", "$folder\licenses" -File -ErrorAction Ignore)
    $files = @($files | Where-Object { $_.Name -match '^(un)?licen[sc]e|^copying|^notice|^copyright' -or $_.Directory.Name -eq 'licenses' } | Sort-Object FullName -Unique)
    if (-not $files) { $without += $package; continue }
    foreach ($file in $files) { Add-Text ([IO.File]::ReadAllText($file.FullName)) $name }
}
Add-Text ([IO.File]::ReadAllText("$root\crates\board\modules\COPYING")) 'PawnIO.Modules 0.2.12 (LGPL-2.1-or-later)'
$fontLicense = [IO.File]::ReadAllText("$root\crates\app\ui\fonts\OFL-HostGrotesk.txt")
if ([string]::IsNullOrWhiteSpace($fontLicense)) { throw 'The Host Grotesk licence is empty.' }
Add-Text $fontLicense 'Host Grotesk (subset, OFL-1.1)'

# Some packages leave their text behind in the repository. A standard text is the same everywhere. Others are in installer\licenses.
$missing = 0
$standard = [ordered]@{ 'Apache-2.0' = '^Apache License Version 2\.0'; 'BSL-1.0' = '^Boost Software License' }
foreach ($package in $without) {
    $name = "$($package.name) $($package.version) ($($package.license))"
    $own = "$root\installer\licenses\$($package.name).txt"
    $kind = @($standard.Keys | Where-Object { $package.license -match "\b$([regex]::Escape($_))\b" })[0]
    $key = if ($kind) { @($texts.Keys | Where-Object { $_ -match $standard[$kind] })[0] }
    if (Test-Path -LiteralPath $own) { Add-Text ([IO.File]::ReadAllText($own)) $name }
    elseif ($key) { $texts[$key].Names.Add($name) }
    else { $missing++; Write-Warning "No licence text: $name" }
}

$line = '-' * 80
$parts = foreach ($entry in $texts.Values) { "$line`n$(($entry.Names | Select-Object -Unique) -join "`n")`n$line`n`n$($entry.Text)`n`n" }
$intro = "noCUE contains the following libraries, modules and font. Where a library offers several licences, any of them may be used.`n`n"
[IO.File]::WriteAllText($Out, $intro + ($parts -join ''), [Text.UTF8Encoding]::new($false))
Write-Host "$($found.Count) packages, $($texts.Count) texts, $missing without a text, $((Get-Item -LiteralPath $Out).Length) bytes: $Out"
if ($missing) { throw 'Add the missing licence texts to installer\licenses.' }
