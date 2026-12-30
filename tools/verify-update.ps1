# SPDX-License-Identifier: GPL-3.0-or-later
# Run from a trusted copy of the source. Keep the installer and its .exe.sig together.
param([Parameter(Mandatory)][string]$Installer)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$path = (Get-Item -LiteralPath $Installer -Force).FullName
$root = Split-Path -Parent $PSScriptRoot
$pin = [IO.File]::ReadAllBytes((Join-Path $root 'crates\app\assets\update-key.bin'))
if ($pin.Length -ne 72 -or [BitConverter]::ToString($pin, 0, 8) -cne '45-43-53-31-20-00-00-00') {
    throw 'Expected the noCUE P-256 public key.'
}
$sidecar = [IO.File]::OpenRead("$path.sig")
try {
    $signature = [byte[]]::new(64)
    if ($sidecar.Length -ne 64 -or $sidecar.Read($signature, 0, 64) -ne 64) {
        throw 'The installer signature must be exactly 64 bytes.'
    }
} finally { $sidecar.Dispose() }

$stream = [IO.File]::OpenRead($path)
try {
    if ($stream.Length -le 0 -or $stream.Length -gt 100MB) { throw 'Invalid installer size.' }
    $key = [Security.Cryptography.CngKey]::Import($pin, [Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
    try {
        $verifier = [Security.Cryptography.ECDsaCng]::new($key)
        try {
            $verifier.HashAlgorithm = [Security.Cryptography.CngAlgorithm]::Sha256
            if (-not $verifier.VerifyData($stream, $signature)) { throw 'The noCUE signature is invalid.' }
        } finally { $verifier.Dispose() }
    } finally { $key.Dispose() }

    # Check version metadata only after authenticating the exact bytes.
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($path)
    $version = $info.ProductVersion.TrimEnd()
    $product = $info.ProductMajorPart, $info.ProductMinorPart, $info.ProductBuildPart, $info.ProductPrivatePart
    $file = $info.FileMajorPart, $info.FileMinorPart, $info.FileBuildPart, $info.FilePrivatePart
    if ($info.ProductName.TrimEnd() -cne 'noCUE' -or [IO.Path]::GetFileName($path) -cne "noCUE-$version-x64.exe" -or
        ($product -join '.') -cne "$version.0" -or ($file -join '.') -cne "$version.0") {
        throw 'The signed installer does not match its product name and version.'
    }
    Write-Host "Verified the noCUE $version installer signature."
} finally { $stream.Dispose() }
