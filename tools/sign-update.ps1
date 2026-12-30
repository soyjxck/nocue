# SPDX-License-Identifier: GPL-3.0-or-later
# Used by package.ps1 -SignUpdate. Only the public half leaves the Windows key store.
param(
    [Parameter(Mandatory)][ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+\z')][string]$Version,
    [switch]$CheckKeyOnly
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$pin = [IO.File]::ReadAllBytes((Join-Path $root 'crates\app\assets\update-key.bin'))
$provider = [Security.Cryptography.CngProvider]::MicrosoftSoftwareKeyStorageProvider
$key = [Security.Cryptography.CngKey]::Open('noCUE.Release.P256.v1', $provider)
try {
    if ($key.Algorithm.Algorithm -cne 'ECDSA_P256' -or $key.ExportPolicy -ne [Security.Cryptography.CngExportPolicies]::None) {
        throw 'The noCUE signing key must be a non-exportable ECDSA P-256 key.'
    }
    $public = $key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
    if ([Convert]::ToBase64String($pin) -cne [Convert]::ToBase64String($public)) {
        throw 'The Windows signing key does not match the noCUE update key.'
    }
    if ($CheckKeyOnly) { return }

    $path = Join-Path $root "artifacts\package\noCUE-$Version-x64.exe"
    $stream = [IO.File]::OpenRead($path)
    try {
        $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($path)
        $product = $info.ProductMajorPart, $info.ProductMinorPart, $info.ProductBuildPart, $info.ProductPrivatePart
        $file = $info.FileMajorPart, $info.FileMinorPart, $info.FileBuildPart, $info.FilePrivatePart
        if ($info.ProductName.TrimEnd() -cne 'noCUE' -or $info.ProductVersion.TrimEnd() -cne $Version -or
            ($product -join '.') -cne "$Version.0" -or ($file -join '.') -cne "$Version.0" -or
            $stream.Length -le 0 -or $stream.Length -gt 100MB) {
            throw 'Check the installer product, version and size before signing.'
        }
        $signer = [Security.Cryptography.ECDsaCng]::new($key)
        try {
            $signer.HashAlgorithm = [Security.Cryptography.CngAlgorithm]::Sha256
            $signature = $signer.SignData($stream)
        } finally { $signer.Dispose() }
        if ($signature.Length -ne 64) { throw 'Expected a 64-byte P-256 signature.' }

        # Replace a previous build's signature without truncating its file in place.
        $destination = "$path.sig"
        $temporary = "$destination.$([Guid]::NewGuid().ToString('N')).tmp"
        $output = [IO.File]::Open($temporary, 'CreateNew', 'Write', 'None')
        try {
            try { $output.Write($signature, 0, $signature.Length) } finally { $output.Dispose() }
            if ([IO.File]::Exists($destination)) {
                [IO.File]::Replace($temporary, $destination, [System.Management.Automation.Language.NullString]::Value)
            } else {
                [IO.File]::Move($temporary, $destination)
            }
        } finally { [IO.File]::Delete($temporary) }
        & "$PSScriptRoot\verify-update.ps1" -Installer $path
    } finally { $stream.Dispose() }
} finally { $key.Dispose() }
