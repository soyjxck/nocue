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
function Get-CheckoutRoot([string]$folder) {
    $dir = Get-Item -LiteralPath $folder
    while ($dir) {
        if (Test-Path -LiteralPath (Join-Path $dir.FullName '.git')) { return $dir.FullName }
        $dir = $dir.Parent
    }
    throw "Could not find the Git checkout for $folder."
}

function Read-LicenseText([string]$path, [string]$base) {
    # Git on Windows often checks a symlink out as a file containing its target.
    for ($depth = 0; $depth -lt 8; $depth++) {
        $text = [IO.File]::ReadAllText($path).Trim()
        if ($text -notmatch '^(?:[\w.-]+[\\/])*(?:(?:un)?licen[sc]e|copying|notice|copyright)[\w.-]*$') { return $text }
        $path = [IO.Path]::GetFullPath((Join-Path (Split-Path -Parent $path) $text))
        if (!$path.StartsWith("$base\", [StringComparison]::OrdinalIgnoreCase)) {
            throw "Licence link leaves the dependency folder: $path"
        }
    }
    throw "Could not resolve licence link: $path"
}

function Add-Text([string]$text, [string]$name) {
    $text = ($text -replace "`r`n?", "`n" -replace "[ `t]+(?=`n)", '').Trim()
    $key = $text -replace '\s+', ' '
    if ($text.Length -lt 100) { throw "Empty, incomplete or unresolved licence for $name." }
    if (-not $texts.Contains($key)) { $texts[$key] = @{ Text = $text; Names = [Collections.Generic.List[string]]::new() } }
    $texts[$key].Names.Add($name)
}
foreach ($package in $found) {
    $name = "$($package.name) $($package.version) ($($package.license))"
    $folder = Split-Path -Parent $package.manifest_path
    $base = $folder
    $files = @(Get-ChildItem -LiteralPath $folder -File) + @(Get-ChildItem -Path "$folder\LICENSES", "$folder\licenses" -File -ErrorAction Ignore)
    if ($package.source -like 'git+*') {
        # GPUI's crate links cover Apache, but the embedded rust-glass shader
        # has its own MIT notice at the top of the same checkout.
        $base = Get-CheckoutRoot $folder
        $files += @(Get-ChildItem -LiteralPath $base -File)
    }
    $files = @($files | Where-Object { $_.Name -match '^(un)?licen[sc]e|^copying|^notice|^copyright' -or $_.Directory.Name -eq 'licenses' } | Sort-Object FullName -Unique)
    if (-not $files) { $without += $package; continue }
    foreach ($file in $files) { Add-Text (Read-LicenseText $file.FullName $base) $name }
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
$bundle = $intro + ($parts -join '')
if ($found.name -contains 'gpui' -and ($bundle -notmatch 'Zed Industries' -or $bundle -notmatch 'Mohammad Amara')) {
    throw 'Missing GPUI or rust-glass notice. Check the licences in the GPUI checkout.'
}
[IO.File]::WriteAllText($Out, $bundle, [Text.UTF8Encoding]::new($false))
Write-Host "$($found.Count) packages, $($texts.Count) texts, $missing without a text, $((Get-Item -LiteralPath $Out).Length) bytes: $Out"
if ($missing) { throw 'Add the missing licence texts to installer\licenses.' }
