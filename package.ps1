# Local default: offline. CI: ./package.ps1 -Online -Release -Tag $env:BUILD_TAG
[CmdletBinding()]
param(
    [switch] $Online,
    [switch] $Release,
    [switch] $Development,
    [string] $Tag,
    [string] $Notes = ''
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($Tag -and -not $Release) { throw '-Tag requires -Release so the requested tag can never label a dirty/development build.' }
if ($Development -and ($Release -or $Tag)) { throw '-Development cannot be combined with -Release or -Tag.' }
. (Join-Path $PSScriptRoot 'scripts/version.ps1')

Push-Location $PSScriptRoot
$previousRelease = $env:OVOV_RELEASE_BUILD
$previousTag = $env:OVOV_RELEASE_TAG
$previousDevelopment = $env:OVOV_DEVELOPMENT_BUILD
try {
    $version = Get-OvovVersion -Root $PSScriptRoot -Release:$Release -Tag $Tag -Development:$Development
    $env:OVOV_DEVELOPMENT_BUILD = if ($Development) { '1' } else { '0' }
    $env:OVOV_RELEASE_BUILD = if ($Release) { '1' } else { '0' }
    $env:OVOV_RELEASE_TAG = if ($Release) { $version } else { $null }
    $cargoArgs = @('build', '--release', '--locked', '--target', 'x86_64-pc-windows-msvc')
    if (-not $Online) { $cargoArgs += '--offline' }
    Write-Host "Building $version (online=$Online, strict release=$Release)..."
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)" }

    $targetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot 'target' }
    $source = Join-Path $targetRoot 'x86_64-pc-windows-msvc/release/OvOvOvertime.exe'
    if ((Get-Item -LiteralPath $source).VersionInfo.ProductVersion -cne $version) {
        throw 'Built executable version does not match the resolved Git version; refusing to package stale output.'
    }
    $output = Join-Path $PSScriptRoot "dist/$version"
    New-Item -ItemType Directory -Force -Path $output | Out-Null
    $executable = Join-Path $output 'OvOvOvertime-windows-x86_64.exe'
    Copy-Item -LiteralPath $source -Destination $executable -Force
    Write-OvovUpdateManifest -Executable $executable -Tag $version -Destination (Join-Path $output 'update.json') -Notes $Notes
    Copy-Item -LiteralPath $executable -Destination (Join-Path $PSScriptRoot 'dist/加班时长小助手.exe') -Force
    Write-Host "Package: $output (exe + update.json)"
} finally {
    $env:OVOV_RELEASE_BUILD = $previousRelease
    $env:OVOV_RELEASE_TAG = $previousTag
    $env:OVOV_DEVELOPMENT_BUILD = $previousDevelopment
    Pop-Location
}
