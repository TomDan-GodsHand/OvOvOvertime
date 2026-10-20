# 构建并生成发布产物：dist/加班时长小助手.exe
# 用法：powershell -ExecutionPolicy Bypass -File package.ps1
$ErrorActionPreference = 'Stop'

Push-Location $PSScriptRoot
try {
    Write-Host '正在构建 release（离线）...'
    cargo build --offline --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)" }

    $dist = Join-Path $PSScriptRoot 'dist'
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $src = Join-Path $PSScriptRoot 'target\release\OvOvOvertime.exe'
    $dst = Join-Path $dist '加班时长小助手.exe'
    Copy-Item -Path $src -Destination $dst -Force

    $size = [math]::Round((Get-Item $dst).Length / 1MB, 2)
    Write-Host "发布产物: $dst ($size MB)"
} finally {
    Pop-Location
}
