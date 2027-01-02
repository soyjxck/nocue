# SPDX-License-Identifier: GPL-3.0-or-later
# Build from a trusted local API. Never start Fan Control or copy its files to the package.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$FanControlApi,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [ValidatePattern('^\d+\.\d+\.\d+(-[a-zA-Z0-9.-]+)?$')][string]$Version = '0.7.0'
)
$ErrorActionPreference = 'Stop'
$api = (Get-Item -LiteralPath $FanControlApi).FullName
if ([Reflection.AssemblyName]::GetAssemblyName($api).Name -cne 'FanControl.Plugins') {
    throw 'Use FanControl.Plugins.dll from a trusted Fan Control installation.'
}

$out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$stage = Join-Path $out 'stage'
$build = Join-Path $out 'build'
$offline = Join-Path $out 'offline'
[void][IO.Directory]::CreateDirectory($offline)
$project = Join-Path $PSScriptRoot 'FanControl.NoCue.csproj'
& dotnet build $project --configuration Release --artifacts-path $build --disable-build-servers -m:1 `
    "-p:FanControlApi=$api" "-p:Version=$Version" "-p:RestoreSources=$offline" -p:NuGetAudit=false `
    -p:UseSharedCompilation=false -p:DebugType=None -p:DebugSymbols=false -p:IncludeSourceRevisionInInformationalVersion=false
if ($LASTEXITCODE) { throw 'The plugin did not build. Check the .NET 10 SDK and Fan Control API.' }

$binary = Join-Path $build 'bin\FanControl.NoCue\release\FanControl.NoCue.dll'
if ([Reflection.AssemblyName]::GetAssemblyName($binary).Name -cne 'FanControl.NoCue') {
    throw 'Unexpected plugin assembly.'
}
[void][IO.Directory]::CreateDirectory($stage)
$dll = Join-Path $stage 'FanControl.NoCue.dll'

# Only listed files can reach the archive, even when rebuilding beside a personal profile.
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$license = @("$PSScriptRoot\LICENSE.txt", "$root\LICENSE", "$root\LICENSE.txt") |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
$style = @("$PSScriptRoot\hub.css", "$PSScriptRoot\..\hub.css") |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
if (!$license -or !$style) { throw 'Use the complete source tree or the full plugin package with its licence and editor styles.' }

$files = [ordered]@{'FanControl.NoCue.dll' = $binary; 'LICENSE.txt' = $license; 'hub.css' = $style}
foreach ($name in 'README.md', 'setup.ps1', 'build.ps1', 'curves.css', 'profile.js', 'curves.js', 'FanControl.NoCue.csproj',
         'src/Airflow.cs', 'src/Feed.cs', 'src/NoCuePlugin.cs', 'src/ServicePipe.cs', 'src/Temperatures.cs', 'src/Wire.cs') {
    $files[$name] = Join-Path $PSScriptRoot $name
}
foreach ($name in 'curves.test.cjs','tests/Fakes.cs','tests/Program.cs','tests/Simulation.csproj','tests/setup.test.ps1') {
    $testFile = Join-Path $PSScriptRoot $name
    if (Test-Path -LiteralPath $testFile -PathType Leaf) { $files[$name] = $testFile }
}
$editor = [IO.File]::ReadAllText("$PSScriptRoot\index.html").Replace('../hub.css','hub.css').Replace(
    '../index.html','README.md').Replace('noCUE tools','Setup guide')
[IO.File]::WriteAllText("$stage\index.html", $editor)
$files['index.html'] = "$stage\index.html"

Add-Type -AssemblyName System.IO.Compression
$archive = Join-Path $out "FanControl.NoCue-$Version.zip"
$stream = [IO.MemoryStream]::new()
try {
    $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create, $true)
    try {
        foreach ($file in $files.GetEnumerator()) {
            $path = Join-Path $stage $file.Key
            if ($file.Value -ne $path) {
                [void][IO.Directory]::CreateDirectory((Split-Path -Parent $path))
                [IO.File]::Copy($file.Value, $path, $true)
            }
            $entry = $zip.CreateEntry($file.Key)
            # Ignore file timestamps so unchanged inputs yield a stable archive.
            $entry.LastWriteTime = [DateTimeOffset]::new(2000, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
            $output = $entry.Open()
            try {
                $bytes = [IO.File]::ReadAllBytes($path)
                $output.Write($bytes, 0, $bytes.Length)
            } finally { $output.Dispose() }
        }
    } finally { $zip.Dispose() }
    [IO.File]::WriteAllBytes($archive, $stream.ToArray())
} finally { $stream.Dispose() }
Get-FileHash -LiteralPath $dll, $archive -Algorithm SHA256
