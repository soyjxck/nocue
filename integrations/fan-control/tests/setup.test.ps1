# SPDX-License-Identifier: GPL-3.0-or-later
# Only use synthetic host directories. No host or plugin code is loaded.
param(
    [Parameter(Mandatory)][string]$FanControlApi,
    [Parameter(Mandatory)][string]$Package
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$zip = (Get-Item -LiteralPath $Package).FullName
$root = Join-Path (Split-Path -Parent $zip) ("fake host " + [guid]::NewGuid().ToString('N'))
$unpacked = Join-Path $root 'package'
$fake = Join-Path $root 'Fan Control'
$plugins = Join-Path $fake 'Plugins'
$target = Join-Path $plugins 'FanControl.NoCue.dll'
$setup = Join-Path $unpacked 'setup.ps1'
$runtime = Join-Path $fake 'FanControl.runtimeconfig.json'
$envNames = 'ProgramFiles', 'ProgramW6432', 'LOCALAPPDATA'
$previous = @{}
function Assert-Result([bool]$Ok, [string]$Why) { if (!$Ok) { throw $Why } }
function Assert-Rejected([scriptblock]$Operation, [string]$Reason) {
    try { & $Operation | Out-Null } catch {
        if ($_.Exception.Message -notmatch $Reason) { throw }
        return
    }
    throw "Expected a refusal matching $Reason"
}
# This stub lives in the test script's scope only.
function Get-Process([string]$Name) {
    Assert-Result ($Name -eq 'FanControl*') 'Unexpected process query.'
    if ($running) { 'Fake process' }
}
try {
    foreach ($key in $envNames) {
        $previous[$key] = [Environment]::GetEnvironmentVariable($key)
        [Environment]::SetEnvironmentVariable($key, $root)
    }
    [void][IO.Directory]::CreateDirectory($fake)
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, $unpacked)
    Assert-Result ((Get-FileHash -LiteralPath $setup).Hash -eq
                   (Get-FileHash -LiteralPath "$PSScriptRoot\..\setup.ps1").Hash) 'Setup script differs from this checkout.'
    $entries = @(Get-ChildItem -LiteralPath $unpacked -Recurse -File)
    Assert-Result (@($entries | Where-Object Extension -eq '.dll').Count -eq 1) 'Unexpected additional DLL.'
    Assert-Result (!($entries | Where-Object Extension -in '.pdb', '.json', '.exe')) 'Unexpected user files or binaries.'
    foreach ($item in 'LICENSE.txt','index.html','hub.css','curves.css','profile.js','curves.js','build.ps1','src/Feed.cs','FanControl.NoCue.csproj') {
        Assert-Result (Test-Path -LiteralPath "$unpacked\$item" -PathType Leaf) "Missing package file $item"
    }
    $editor = [IO.File]::ReadAllText("$unpacked\index.html")
    Assert-Result (!$editor.Contains('../') -and $editor.Contains('href="hub.css"')) 'Editor links leave the package.'
    Assert-Rejected { & $setup } 'not found'
    [IO.File]::WriteAllText("$fake\FanControl.exe", 'fake')
    Copy-Item -LiteralPath $FanControlApi -Destination "$fake\FanControl.Plugins.dll"
    Assert-Rejected { & $setup -Install } 'Cannot verify'
    [IO.File]::WriteAllText($runtime, '{"runtimeOptions":{"tfm":"net8.0"}}')
    Assert-Rejected { & $setup -Install } '\.NET 10'
    [IO.File]::WriteAllText($runtime, '{"runtimeOptions":{"tfm":"net10.0"}}')
    $running = $false
    $report = & $setup
    Assert-Result ([bool]($report -match 'Check complete')) 'No status for a dry run.'
    & $setup -WhatIf -Install
    Assert-Rejected { & $setup -PluginPath "$fake\FanControl.Plugins.dll" -Install } 'Expected the noCUE'
    $running = $true
    Assert-Rejected { & $setup -Install } 'Close Fan Control'
    $running = $false
    [void][IO.Directory]::CreateDirectory("$root\FanControl")
    [IO.File]::WriteAllText("$root\FanControl\FanControl.exe", 'second fake')
    Assert-Rejected { & $setup -Install } 'Multiple copies'
    Assert-Result (!(Test-Path -LiteralPath $plugins)) 'A dry run or a refused request changed the host.'
    & $setup -FanControlDirectory $fake -Install
    Assert-Result ((Get-FileHash $target).Hash -eq (Get-FileHash "$unpacked\FanControl.NoCue.dll").Hash) 'Wrong DLL.'
    [IO.File]::WriteAllText("$plugins\FanControl.NoCue.json", 'preserve')
    $report = & $setup -FanControlDirectory $fake -Install
    Assert-Result ([bool]($report -match 'already installed')) 'Repeated install was not idempotent.'
    [IO.File]::WriteAllText($target, 'different')
    Assert-Rejected { & $setup -FanControlDirectory $fake -Install } 'Another plugin version'
    Assert-Result ([IO.File]::ReadAllText($target) -eq 'different') 'Overwrote an existing plugin.'
    Assert-Result ([IO.File]::ReadAllText("$plugins\FanControl.NoCue.json") -eq 'preserve') 'Overwrote a profile.'
    Write-Output 'Package and fake installation tests passed.'
} finally {
    foreach ($entry in $previous.GetEnumerator()) { [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value) }
    $absolute = [IO.Path]::GetFullPath($root)
    if ((Split-Path -Parent $absolute) -eq (Split-Path -Parent $zip) -and
        (Split-Path -Leaf $absolute) -match '^fake host [0-9a-f]{32}$' -and (Test-Path -LiteralPath $absolute)) {
        Remove-Item -LiteralPath $absolute -Force -Recurse
    }
}
