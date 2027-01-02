# SPDX-License-Identifier: GPL-3.0-or-later
param(
    [string]$Compiler = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    [switch]$SignUpdate,
    [switch]$Development,
    [string]$FanControlApi,
    [switch]$CheckGuides
)
$ErrorActionPreference = 'Stop'
if ($Development -and $SignUpdate) { throw 'Development packages cannot be signed as updates.' }
$root = Split-Path -Parent $PSScriptRoot

function Get-PackageFiles([string]$version, [string]$out) {
    # Keep the two explicit installer lists as the only source of package inputs.
    # The staged Markdown keeps offline links and sends source links to this tag.
    $files = [ordered]@{}
    $installed = @{}
    foreach ($script in 'noCUE.iss', 'integrations.iss') {
        foreach ($line in Get-Content -LiteralPath "$root\installer\$script") {
            if (!$line.StartsWith('Source: "..\')) { continue }
            if ($line -cnotmatch '^Source: "\.\.\\([\w@.\\-]+)"; DestDir: "\{app\}([^"]*)"; (?:DestName: "([^"]+)"; )?Flags: ignoreversion$') {
                throw "Unexpected installer entry: $line"
            }
            $name = $Matches[1]
            if (!(Test-Path -LiteralPath "$root\$name" -PathType Leaf)) { throw "Missing installer input: $name" }
            $leaf = if ($Matches[3]) { $Matches[3] } else { Split-Path -Leaf $name }
            $dest = "$($Matches[2])\$leaf".TrimStart('\')
            if ($name.Contains('..') -or ($name.EndsWith('.md') -and $name -cne $dest)) { throw "Unexpected guide path: $line" }
            $files[$name] = $line
            $installed[$dest] = $true
        }
    }
    if (!$installed.ContainsKey("docs\releases\$version.md")) { throw "Add the $version release notes to noCUE.iss." }
    foreach ($name in $files.Keys) {
        if (!$name.EndsWith('.md')) { $files[$name]; continue }
        $src = Join-Path $root $name
        $folder = Split-Path -Parent $src
        $text = [IO.File]::ReadAllText($src)
        $text = [regex]::Replace($text, '(?<=\]\()([\w@./-]+)(?=[#)])', {
            param($link)
            $path = [IO.Path]::GetFullPath((Join-Path $folder $link.Value))
            if (!$path.StartsWith("$root\", [StringComparison]::OrdinalIgnoreCase)) { throw "$name links outside the checkout." }
            $target = $path.Substring($root.Length + 1)
            if ($installed.ContainsKey($target)) { return $link.Value }
            if ($target -eq 'LICENSE' -and $installed.ContainsKey('LICENSE.txt')) { return $link.Value + '.txt' }
            if (!(Test-Path -LiteralPath $path)) { throw "Missing link in $name to $($link.Value)" }
            $kind = if (Test-Path -LiteralPath $path -PathType Container) { 'tree' } else { 'blob' }
            return "https://github.com/soyjxck/nocue/$kind/v$version/" + $target.Replace('\', '/')
        })
        if ($out) {
            $copy = Join-Path $out "guides\$name"
            [void][IO.Directory]::CreateDirectory((Split-Path -Parent $copy))
            [IO.File]::WriteAllText($copy, $text, [Text.UTF8Encoding]::new($false))
            $files[$name].Replace("..\$name", $copy)
        } else {
            $text
        }
    }
}

if ($CheckGuides) {
    $setup = [IO.File]::ReadAllText("$root\installer\noCUE.iss")
    $version = [regex]::Match($setup, '#define ProductVersion "([^"]+)"').Groups[1].Value
    $guides = (Get-PackageFiles $version '') -join [Environment]::NewLine
    if (!$version -or !$guides.Contains("https://github.com/soyjxck/nocue/blob/v$version/") -or
        $guides -match '\]\([\w@./-]+\.rs[#)]') {
        throw 'Check the release tag and source links in the installed guides.'
    }
    Write-Host "Checked the installed guide links for noCUE $version."
    return
}

if (-not (Test-Path -LiteralPath $Compiler -PathType Leaf)) { throw 'Install Inno Setup 6 or specify -Compiler.' }
Push-Location -LiteralPath $root
try {
    $metadata = & cargo metadata --format-version 1 --locked --no-deps
    if ($LASTEXITCODE) { throw 'Could not read the workspace version.' }
    $workspace = $metadata | ConvertFrom-Json
    $version = ($workspace.packages | Where-Object name -eq 'nocue-service').version
    if ($version -notmatch '^\d+\.\d+\.\d+([.-][\w.-]+)?$') { throw 'Invalid noCUE version.' }
    if ($SignUpdate) { & "$PSScriptRoot\sign-update.ps1" -Version $version -CheckKeyOnly }
    # The workspace pins +crt-static for this exact target. Cargo serialises access to the build directory.
    $triple = 'x86_64-pc-windows-msvc'
    $stage = Join-Path $workspace.target_directory "$triple\release"
    $out = Join-Path $root 'artifacts\package'
    if ($Development) { $out = Join-Path $out 'development' }
    [void][IO.Directory]::CreateDirectory($out)
    # Programs remember where their source was, for messages about a crash. That is nobody's business: it names whoever built them.
    $options = Join-Path $out 'cargo.toml'
    $flags = "'--remap-path-prefix=$env:USERPROFILE=~', '--remap-path-prefix=$root=noCUE'"
    [IO.File]::WriteAllText($options, "[target.$triple]`nrustflags = [$flags]`n")
    # One after the other. Built together, they would share the features of their libraries, and the service would get the unsafe code that
    # the window toolkit asks the JPEG decoder for.
    foreach ($program in 'nocue-service', 'nocue-app', 'nocuectl', 'nocue-headset', 'nocue-audio') {
        & cargo build --release --locked --config $options --target $triple -p $program
        if ($LASTEXITCODE) { throw "Building $program failed." }
    }
    foreach ($file in 'nocue-service.exe', 'noCUE.exe', 'nocuectl.exe', 'nocue-eq.exe', 'nocue-audio.exe') {
        $content = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes("$stage\$file"))
        if ($content -match "[\\/]$([regex]::Escape($env:USERNAME))[\\/]") { throw "$file contains the name of the user who built it." }
    }
    # Many licences ask for their text to come with the program.
    & "$PSScriptRoot\licenses.ps1" -Out (Join-Path $out 'licenses.txt')
    $extra = @()
    if ($FanControlApi) {
        # Build on request from this checkout. Never pick up a binary left by an earlier build.
        $plugin = Join-Path $out 'fan-control'
        & "$root\integrations\fan-control\build.ps1" -FanControlApi $FanControlApi -OutputDirectory $plugin -Version $version
        $extra += "/DFanPlugin=$plugin\stage\FanControl.NoCue.dll"
    }
    $include = Join-Path $out 'files.iss'
    [IO.File]::WriteAllLines($include, [string[]](Get-PackageFiles $version $out), [Text.UTF8Encoding]::new($true))
    & $Compiler "/DStage=$stage" "/DProductVersion=$version" "/DLicenses=$out\licenses.txt" "/DPackageFiles=$include" "/O$out" @extra (Join-Path $root 'installer\noCUE.iss')
    if ($LASTEXITCODE) { throw 'Inno Setup compilation failed.' }
    # The source archive comes from this tree, including new files used by the build.
    & "$PSScriptRoot\source.ps1" -Development:$Development
    $installer = "noCUE-$version-x64.exe"
    $assets = @($installer, "noCUE-$version-source.zip")
    if ($SignUpdate) {
        & "$PSScriptRoot\sign-update.ps1" -Version $version
        $assets += "$installer.sig"
    } else {
        Write-Host 'Unsigned local build. For an official release run package.ps1 -SignUpdate.'
    }
    $checksums = foreach ($name in $assets) {
        $digest = Get-FileHash -LiteralPath (Join-Path $out $name) -Algorithm SHA256
        "$($digest.Hash.ToLowerInvariant())  $name"
    }
    [IO.File]::WriteAllText((Join-Path $out 'SHA256SUMS.txt'), ($checksums -join "`n") + "`n", [Text.Encoding]::ASCII)
    $checksums | ForEach-Object { Write-Host $_ }
} finally {
    Pop-Location
}
