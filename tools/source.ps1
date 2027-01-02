# SPDX-License-Identifier: GPL-3.0-or-later
# Package the sources on disk, including new files that Cargo uses before they are committed.
param([switch]$Development, [switch]$CheckOnly)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
$root = Split-Path -Parent $PSScriptRoot

function Assert-RegularPath($item) {
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Refusing to follow a link or junction: $($item.FullName)"
    }
}

# List the files without following links. Only the public paths selected below can reach the zip.
function Get-SourceNames([string]$folder) {
    $dir = Get-Item -LiteralPath (Join-Path $root $folder) -Force
    Assert-RegularPath $dir
    foreach ($item in Get-ChildItem -LiteralPath $dir.FullName -Force) {
        Assert-RegularPath $item
        if ($item.Name -ne '.gitignore' -and $item.Name -notmatch '^[a-z0-9_][a-z0-9_@.-]*$') { continue }
        $name = "$folder/$($item.Name)"
        if ($item.PSIsContainer) {
            if ($item.Name -notin 'target', 'artifacts', 'node_modules', '__pycache__', 'obj') { Get-SourceNames $name }
        } else {
            $name
        }
    }
}

Assert-RegularPath (Get-Item -LiteralPath $root -Force)
$required = @(
    '.gitattributes', '.gitignore', '.github/project-header.svg', '.cargo/config.toml', 'Cargo.toml', 'Cargo.lock', 'rustfmt.toml',
    'LICENSE', 'README.md', 'THIRD-PARTY.md', 'installer/noCUE.iss', 'installer/licenses/taffy.txt',
    'tools/source.ps1', 'tools/package.ps1', 'tools/licenses.ps1', 'tools/usb-report.py',
    'tools/sign-update.ps1', 'tools/verify-update.ps1', 'crates/app/assets/update-key.bin',
    'tools/check_offline.py', 'tools/firmware_report.py', 'tools/test_firmware_report.py', 'tools/test_control.py', 'tools/test_companions.py',
    'tools/test_slipstream.py', 'tools/test_community.py', 'tools/fake-pc/tests/replay.json',
    'integrations/community/report.test.cjs', 'integrations/firmware/test_fwupdtool.py',
    'integrations/fan-control/tests/setup.test.ps1', 'integrations/slipstream/pairing.test.js',
    'integrations/psu/editor.test.cjs', 'integrations/psu/simulation.test.cjs',
    'integrations/platinum/editor.test.js', 'integrations/platinum/test_slot.py',
    'crates/app/app.manifest', 'crates/app/assets/noCUE.ico', 'crates/app/src/view/mod.rs',
    'installer/licenses/seahash.txt', 'installer/licenses/harfrust.txt', 'installer/licenses/pathfinder_geometry.txt',
    'installer/linux/nocue', 'installer/linux/nocue.desktop',
    'installer/linux/package.sh', 'installer/linux/licenses.py', 'installer/linux/smoke.py',
    'installer/linux/test_launcher.py', 'installer/linux/test_package.py',
    'crates/app/src/integrations/index.html', 'crates/app/src/integrations/dashboard.js',
    'crates/app/src/integrations/studio/index.html', 'crates/app/src/integrations/studio/style.css',
    'crates/app/src/integrations/studio/core.js', 'crates/app/src/integrations/studio/clock.js',
    'crates/app/src/integrations/studio/studio.js', 'crates/app/src/integrations/studio/test.cjs',
    'installer/integrations.iss', 'crates/psu/README.md', 'crates/ctl/README.md', 'crates/app/src/integrations/dashboard.test.cjs',
    'integrations/audio/test.cjs', 'integrations/audio/listening.test.cjs', 'integrations/displays/edge.test.cjs', 'integrations/displays/editor.test.cjs',
    'integrations/displays/elite.test.cjs',
    'integrations/fan-control/curves.test.cjs',
    'integrations/fan-control/.gitignore', 'integrations/fan-control/tests/Fakes.cs', 'integrations/fan-control/tests/Program.cs',
    'integrations/fan-control/tests/Simulation.csproj',
    'integrations/home-assistant/tests/fakes.py', 'integrations/home-assistant/tests/state.json', 'integrations/home-assistant/tests/test_nocue.py',
    'integrations/keyboard/editor.test.js', 'integrations/keyboard/profile.test.js',
    'integrations/keyboard/onboard.test.js', 'integrations/keyboard/test_onboard.py',
    'integrations/keyboard/fixtures/unsupported.json',
    'integrations/migration/fixtures/desk.cueprofile', 'integrations/migration/test_migrate.py',
    'integrations/smart-lights/.gitignore', 'integrations/smart-lights/test_bridge.py',
    'integrations/stream-deck/test/inspector.test.mjs', 'integrations/stream-deck/test/stream-deck.test.mjs',
    'integrations/stream-deck/pack_manual.py', 'integrations/stream-deck/test/test_pack_manual.py',
    'crates/app/src/integrations/style.css', 'crates/app/src/integrations/manifest.webmanifest', 'docs/images/nocue.svg',
    'crates/app/ui/fonts/HostGrotesk.ttf', 'crates/app/ui/fonts/OFL-HostGrotesk.txt',
    'crates/app/assets/demo/Hills.jpg', 'crates/app/assets/demo/Rings.gif', 'crates/app/assets/demo/Sunset.png',
    'crates/board/README.md', 'crates/board/modules/COPYING', 'crates/screen/DESIGNS.md',
    'crates/engine/fixtures/icue/cooling/configurations', 'crates/known/devices.csv',
    'crates/peripheral/facts/make.py', 'crates/peripheral/facts/keyboards.txt', 'crates/peripheral/facts/mice.txt',
    'tests/fixtures/commander-core-fw2.0.19.json'
)
# Only ship companion files explicitly listed in the installer. A user's own
# bridge settings, build outputs and credentials must never be swept up.
foreach ($line in (Get-Content -LiteralPath (Join-Path $root 'installer/integrations.iss'))) {
    if ($line.StartsWith(';') -or !$line.Trim()) { continue }
    if ($line -cnotmatch '^Source: "\.\.\\(integrations\\[A-Za-z0-9_@.\\-]+)"; DestDir: "\{app\}\\[A-Za-z0-9_@.\\-]+"; Flags: ignoreversion$') {
        throw "Unexpected integration input: $line"
    }
    $required += $Matches[1].Replace('\','/')
}
foreach ($tray in 'dark', 'dark-alert', 'light', 'light-alert') { $required += "crates/app/assets/tray-$tray.ico" }
foreach ($module in 'AMDFamily10', 'AMDFamily17', 'IntelMSR', 'SmbusI801', 'SmbusPIIX4') {
    $required += "crates/board/modules/$module.bin"
}
$optional = @('CHANGELOG.md', 'SECURITY.md', 'CONTRIBUTING.md', '.github/SECURITY.md', '.github/FUNDING.yml')
$public = @(
    foreach ($name in ($required + $optional)) {
        if (!$name.Contains('/') -and (Test-Path -LiteralPath (Join-Path $root $name))) {
            Assert-RegularPath (Get-Item -LiteralPath (Join-Path $root $name) -Force)
            $name
        }
    }
    foreach ($dir in '.cargo', '.github', 'crates', 'docs', 'installer', 'tests', 'tools', 'integrations') {
        if ($dir -eq '.github' -and !(Test-Path -LiteralPath (Join-Path $root $dir))) { continue }
        foreach ($name in Get-SourceNames $dir) {
            if ($name -in $required -or $name -in $optional -or
                $name -match '^(crates/[\w-]+|tools/(fake-pc|hardware-check|liar))/(Cargo\.toml|build\.rs|(src|tests)/[\w/-]+\.rs)$' -or
                $name -match '^docs/((?!AGENTS\.md$)[\w-]+\.md|releases/[\w.-]+\.md|images/[\w-]+\.(svg|png|jpg|webp))$') {
                $name
            }
        }
    }
)
foreach ($name in $required) {
    if ($name -cnotin $public) { throw "Missing required source: $name" }
}

if ($CheckOnly) { & "$PSScriptRoot\package.ps1" -CheckGuides }

# Git is only a cross-check. Never add unreviewed inputs to the archive.
if ($CheckOnly -and (Test-Path -LiteralPath (Join-Path $root '.git')) -and (Get-Command git -ErrorAction Ignore)) {
    $tracked = & git -C $root ls-files
    if ($LASTEXITCODE) { throw 'Could not check tracked sources.' }
    foreach ($name in $tracked) {
        if ($name -cnotin $public -and (Test-Path -LiteralPath (Join-Path $root $name) -PathType Leaf)) {
            Write-Warning "Tracked file outside the source archive: $name"
        }
    }
}

Push-Location -LiteralPath $root
try {
    $metadata = & cargo metadata --format-version 1 --locked --no-deps
    if ($LASTEXITCODE) { throw 'Could not read workspace metadata.' }
    $workspace = $metadata | ConvertFrom-Json
    $version = ($workspace.packages | Where-Object name -eq 'nocue-service').version
    if ($version -notmatch '^\d+\.\d+\.\d+([.-][\w.-]+)?$') { throw 'Invalid noCUE version.' }
    foreach ($package in $workspace.packages) {
        foreach ($path in @($package.manifest_path) + $package.targets.src_path) {
            if (!$path.StartsWith("$root\", [StringComparison]::OrdinalIgnoreCase) -or
                $path.Substring($root.Length + 1).Replace('\', '/') -cnotin $public) { throw "Missing Cargo source: $path" }
        }
    }
} finally { Pop-Location }

# Fix the order and DOS timestamps so two runs on an unchanged checkout give the same archive.
[Array]::Sort($public, [StringComparer]::Ordinal)
$stamp = [DateTimeOffset]::new(1980, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
$private = @($root, $env:USERPROFILE) | ForEach-Object { [regex]::Escape($_.Replace('\','/')) }
$private += '-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----|\b(?:gh[pousr]_|github_pat_)[a-zA-Z0-9_]{30,}'
$archive = [IO.MemoryStream]::new()
try {
    $zip = [IO.Compression.ZipArchive]::new($archive, 'Create', $true)
    try {
        foreach ($name in $public) {
            $bytes = [IO.File]::ReadAllBytes((Join-Path $root $name))
            # Only an ECS1 P-256 public blob may occupy the key slot in the public source.
            if ($name -eq 'crates/app/assets/update-key.bin' -and
                ($bytes.Length -ne 72 -or [BitConverter]::ToString($bytes, 0, 8) -cne '45-43-53-31-20-00-00-00')) {
                throw 'Expected a 72-byte CNG P-256 public key.'
            }
            $text = [Text.Encoding]::UTF8.GetString($bytes) -replace '\\+', '/'
            if ($text -match ($private -join '|')) { throw "Check $name for a private path or credential." }
            $entry = $zip.CreateEntry("noCUE-$version/$name")
            $entry.LastWriteTime = $stamp
            $stream = $entry.Open()
            try { $stream.Write($bytes, 0, $bytes.Length) } finally { $stream.Dispose() }
        }
    } finally { $zip.Dispose() }

    # Read back every entry before publishing. Catch files edited during packaging as well.
    $archive.Position = 0
    $zip = [IO.Compression.ZipArchive]::new($archive, 'Read', $true)
    try {
        if ($zip.Entries.Count -ne $public.Count) { throw 'Incomplete source archive.' }
        for ($i = 0; $i -lt $public.Count; $i++) {
            $name = $public[$i]
            $entry = $zip.Entries[$i]
            if ($entry.FullName -cne "noCUE-$version/$name") { throw "Unexpected entry: $($entry.FullName)" }
            $stream = $entry.Open()
            try { $hash = (Get-FileHash -InputStream $stream).Hash } finally { $stream.Dispose() }
            if ($hash -ne (Get-FileHash -LiteralPath (Join-Path $root $name)).Hash) { throw "Source changed: $name" }
        }
    } finally { $zip.Dispose() }

    if ($CheckOnly) {
        Write-Host "Verified $($public.Count) source files in memory. No archive was written."
        return
    }
    $out = $root
    $folders = @('artifacts', 'package')
    if ($Development) { $folders += 'development' }
    foreach ($folder in $folders) {
        $out = Join-Path $out $folder
        Assert-RegularPath ([IO.Directory]::CreateDirectory($out))
    }
    $result = Join-Path $out "noCUE-$version-source.zip"
    if (Test-Path -LiteralPath $result) { Assert-RegularPath (Get-Item -LiteralPath $result -Force) }
    [IO.File]::WriteAllBytes($result, $archive.ToArray())
    Write-Host "$((Get-FileHash -LiteralPath $result).Hash)  $result ($($public.Count) files)"
} finally { $archive.Dispose() }
