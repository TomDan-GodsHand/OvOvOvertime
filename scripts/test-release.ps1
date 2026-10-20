# Runs without Cargo, network, commits, or actual tags/releases.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'version.ps1')
function Assert-Equal($Actual, $Expected) {
    if ($Actual -cne $Expected) { throw "Expected '$Expected', got '$Actual'." }
}
function Assert-Throws([scriptblock] $Action) {
    $thrown = $false
    try { & $Action | Out-Null } catch { $thrown = $true }
    if (-not $thrown) { throw 'Expected operation to fail.' }
}
foreach ($tag in @('v0.0.0', 'v1.2.3', 'v65535.2.3', 'v1.2.3-rc.1', 'v1.2.3-0', 'v1.2.3-01a')) {
    Assert-Equal (Test-OvovTag $tag) $true
}
foreach ($tag in @('', '1.2.3', 'v01.2.3', 'v1.2', 'v1x2x3', 'v1.2.3.4', 'v65536.0.0', 'v1.2.3-', 'v1.2.3-rc..1', 'v1.2.3-01', 'v1.2.3+build', "v1.2.3`n", 'v1.2.3-中文')) {
    Assert-Equal (Test-OvovTag $tag) $false
}
# Mock the read-only Git adapter. No Git repository is mutated.
$script:fixtureTags = 'v1.2.3'
$script:fixtureDirty = ''
$script:fixtureArchive = $false
function Invoke-OvovGit {
    param([string] $Root, [string[]] $GitArgs)
    if ($script:fixtureArchive) { throw 'No Git metadata' }
    switch ($GitArgs[0]) {
        'rev-parse' { return 'abcdef123456' }
        'status' { return $script:fixtureDirty }
        'tag' { return $script:fixtureTags }
        default { throw 'Unexpected Git operation in test' }
    }
}
Assert-Equal (Get-OvovVersion -Root '.' -Release -Tag 'v1.2.3') 'v1.2.3'
Assert-Equal (Get-OvovVersion -Root '.' -Development) '0.1.0-dev.gabcdef123456'
Assert-Throws { Get-OvovVersion -Root '.' -Release -Development }
Assert-Throws { Get-OvovVersion -Root '.' -Tag 'v1.2.3' -Development }
Assert-Throws { Get-OvovVersion -Root '.' -Release -Tag 'v1.2.4' }
Assert-Throws { Get-OvovVersion -Root '.' -Release -Tag 'v1.2.3; echo bad' }
$script:fixtureDirty = ' M README.md'
Assert-Throws { Get-OvovVersion -Root '.' -Release }
Assert-Equal (Get-OvovVersion -Root '.') '0.1.0-dev.gabcdef123456.dirty'
$script:fixtureDirty = ''
$script:fixtureTags = ''
Assert-Throws { Get-OvovVersion -Root '.' -Release }
Assert-Equal (Get-OvovVersion -Root '.') '0.1.0-dev.gabcdef123456'
$script:fixtureTags = "v1.2.3`nv2.0.0"
Assert-Throws { Get-OvovVersion -Root '.' }
Assert-Equal (Get-OvovVersion -Root '.' -Release -Tag 'v2.0.0') 'v2.0.0'
$script:fixtureTags = 'v2.0.0-rc.1'
Assert-Equal (Get-OvovVersion -Root '.' -Release) 'v2.0.0-rc.1'
$script:fixtureArchive = $true
Assert-Throws { Get-OvovVersion -Root '.' -Release }
Assert-Equal (Get-OvovVersion -Root '.') '0.1.0-dev.archive'

$fixture = Join-Path ([System.IO.Path]::GetTempPath()) ('ovov-release-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $fixture | Out-Null
try {
    $exe = Join-Path $fixture 'OvOvOvertime-windows-x86_64.exe'
    $manifestPath = Join-Path $fixture 'update.json'
    [System.IO.File]::WriteAllText($exe, 'binary fixture')
    Write-OvovUpdateManifest -Executable $exe -Tag 'v1.2.3' -Destination $manifestPath -Notes "line one`n中文 notes"
    $manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
    Assert-Equal $manifest.tag 'v1.2.3'
    Assert-Equal $manifest.asset 'OvOvOvertime-windows-x86_64.exe'
    Assert-Equal $manifest.sha256 (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
    Assert-Equal $manifest.notes "line one`n中文 notes"
    Assert-Equal ($manifest.sha256 -cmatch '^[0-9a-f]{64}$') $true
    $bytes = [System.IO.File]::ReadAllBytes($manifestPath)
    Assert-Equal ($bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) $false
} finally {
    # $fixture is the freshly created exact temporary directory above.
    Remove-Item -LiteralPath $fixture -Recurse -Force
}
Write-Host 'Release version and manifest tests passed.'
