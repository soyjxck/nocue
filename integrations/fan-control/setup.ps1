# SPDX-License-Identifier: GPL-3.0-or-later
# Read-only by default. First install never overwrites a file or edits a host profile.
[CmdletBinding(SupportsShouldProcess)]
param(
    [string]$FanControlDirectory,
    [string]$PluginPath = "$PSScriptRoot\FanControl.NoCue.dll",
    [switch]$Install
)
$ErrorActionPreference = 'Stop'

function Assert-RegularItem([string]$Path, [bool]$Directory = $false) {
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer -ne $Directory -or $item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Use ordinary files and folders, without links or junctions. Check $Path"
    }
}

function Find-FanControlDirectory {
    $base = @($env:ProgramFiles, $env:ProgramW6432, $env:LOCALAPPDATA)
    if ($env:LOCALAPPDATA) { $base += Join-Path $env:LOCALAPPDATA 'Programs' }
    $found = @(foreach ($parent in ($base | Where-Object { $_ } | Sort-Object -Unique)) {
        foreach ($name in 'FanControl', 'Fan Control') {
            $folder = Join-Path $parent $name
            if (Test-Path -LiteralPath "$folder\FanControl.exe" -PathType Leaf) { $folder }
        }
    })
    if (!$found.Count) { throw 'Fan Control was not found. Pass -FanControlDirectory with the folder containing FanControl.exe.' }
    if ($found.Count -gt 1) {
        throw "Multiple copies found. Select one with -FanControlDirectory. Found $($found -join ', ')"
    }
    return $found[0]
}

if (!$FanControlDirectory) { $FanControlDirectory = Find-FanControlDirectory }
$folder = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($FanControlDirectory)
if ($folder -notmatch '^[A-Za-z]:\\') { throw 'Select a local Fan Control folder.' }
$ancestor = [IO.DirectoryInfo]::new($folder)
while ($ancestor) {
    Assert-RegularItem $ancestor.FullName $true
    $ancestor = $ancestor.Parent
}
Assert-RegularItem "$folder\FanControl.exe"
$api = "$folder\FanControl.Plugins.dll"
Assert-RegularItem $api
if ([Reflection.AssemblyName]::GetAssemblyName($api).Name -cne 'FanControl.Plugins') {
    throw 'Unexpected Fan Control API. Select a trusted Fan Control installation.'
}
$config = "$folder\FanControl.runtimeconfig.json"
if (!(Test-Path -LiteralPath $config -PathType Leaf)) {
    throw 'Cannot verify the runtime. Check that this is the .NET 10 edition of Fan Control before copying manually.'
}
Assert-RegularItem $config
if ((Get-Item -LiteralPath $config).Length -gt 65536) { throw 'Unexpected runtime configuration size.' }
$runtime = Get-Content -LiteralPath $config -Raw -Encoding UTF8 | ConvertFrom-Json
if ($runtime.runtimeOptions.tfm -isnot [string] -or $runtime.runtimeOptions.tfm -notmatch '^net10\.0(-windows[\d.]*)?$') {
    throw 'Choose the .NET 10 edition of Fan Control.'
}

$plugins = Join-Path $folder 'Plugins'
if (Test-Path -LiteralPath $plugins) { Assert-RegularItem $plugins $true }
$target = Join-Path $plugins 'FanControl.NoCue.dll'
$profile = Join-Path $plugins 'FanControl.NoCue.json'
if (Test-Path -LiteralPath $profile) {
    Assert-RegularItem $profile
    Write-Output 'Custom profile found. Check it in the offline editor. Setup leaves this file unchanged.'
} else {
    Write-Output 'No custom profile found. The plugin will use its built-in curves.'
}
Write-Output "Fan Control .NET 10 detected in $folder"
Write-Output "Plugin destination is $target"
if (!(Test-Path -LiteralPath $PluginPath -PathType Leaf)) {
    throw 'Plugin missing. Extract the complete plugin package or supply the built DLL with -PluginPath.'
}
Assert-RegularItem $PluginPath
$source = (Get-Item -LiteralPath $PluginPath).FullName
if ([Reflection.AssemblyName]::GetAssemblyName($source).Name -cne 'FanControl.NoCue') {
    throw 'Expected the noCUE plugin assembly.'
}
if (Test-Path -LiteralPath $target) {
    Assert-RegularItem $target
    if ((Get-FileHash -LiteralPath $source).Hash -eq (Get-FileHash -LiteralPath $target).Hash) {
        Write-Output 'This plugin is already installed. No changes made.'
        return
    }
    throw 'Another plugin version exists. With Fan Control closed, back it up outside Plugins before replacing it.'
}
if (!$Install) {
    Write-Output 'Check complete. No changes made. Close Fan Control and repeat with -Install to copy the DLL.'
    return
}
if (Get-Process -Name 'FanControl*' -ErrorAction Stop) {
    throw 'Close Fan Control before installing the plugin. No files changed.'
}
if ($PSCmdlet.ShouldProcess($target, 'Copy the noCUE plugin for supplemental case fans')) {
    [void][IO.Directory]::CreateDirectory($plugins)
    Assert-RegularItem $plugins $true
    [IO.File]::Copy($source, $target, $false)
    Write-Output 'Plugin copied. Check the automatic request before assigning a Max mix with a local baseline.'
}
