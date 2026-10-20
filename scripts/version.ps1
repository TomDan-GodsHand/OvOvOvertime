# Shared by packaging, CI validation and non-Cargo release tests.
Set-StrictMode -Version Latest

function Test-OvovTag {
    param([AllowEmptyString()][string] $Tag)
    if ($Tag -cnotmatch '\Av(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?\z') { return $false }
    $parts = $Tag.Substring(1).Split('-')[0].Split('.')
    foreach ($part in $parts) {
        if ($part.Length -gt 5 -or [int]$part -gt 65535) { return $false }
    }
    if ($Tag.Contains('-')) {
        $pre = $Tag.Substring($Tag.IndexOf('-') + 1)
        foreach ($part in $pre.Split('.')) {
            if ($part -match '^0[0-9]+$') { return $false }
        }
    }
    return $true
}

function Invoke-OvovGit {
    param([string] $Root, [string[]] $GitArgs)
    $output = & git -C $Root @GitArgs 2>$null
    if ($LASTEXITCODE -ne 0) { throw "git $($GitArgs -join ' ') failed (exit $LASTEXITCODE)" }
    return ($output -join "`n").Trim()
}

function Get-OvovVersion {
    param([string] $Root, [switch] $Release, [string] $Tag, [switch] $Development)
    if ($Development -and ($Release -or $Tag)) { throw 'Development cannot be combined with Release or Tag.' }
    if ($Tag -and -not (Test-OvovTag $Tag)) { throw 'Tag must be vMAJOR.MINOR.PATCH[-prerelease]; components <= 65535.' }
    try { $hash = Invoke-OvovGit $Root @('rev-parse', '--short=12', 'HEAD') }
    catch {
        if ($Release -or $Tag) { throw 'Release requires Git metadata and a committed HEAD.' }
        Write-Warning 'Git unavailable: explicit development archive fallback 0.1.0-dev.archive.'
        return '0.1.0-dev.archive'
    }
    $dirty = (Invoke-OvovGit $Root @('status', '--porcelain', '--untracked-files=normal')).Length -gt 0
    if ($Development) {
        if ($dirty) { return "0.1.0-dev.g$hash.dirty" }
        return "0.1.0-dev.g$hash"
    }
    $tagOutput = Invoke-OvovGit $Root @('tag', '--points-at', 'HEAD')
    $tags = @($tagOutput.Split("`n") | Where-Object { Test-OvovTag $_ })
    if ($Tag) {
        $tags = @($tags | Where-Object { $_ -ceq $Tag })
        if ($tags.Count -eq 0) { throw 'Requested release tag does not point at HEAD.' }
    }
    if ($Release -and $dirty) { throw 'Release requires a clean worktree, including untracked files.' }
    if ($tags.Count -gt 1) { throw 'Multiple version tags point at HEAD; specify -Tag.' }
    if (-not $dirty -and $tags.Count -eq 1) { return $tags[0] }
    if ($Release) { throw 'Release requires an exact canonical Git version tag.' }
    if ($dirty) { return "0.1.0-dev.g$hash.dirty" }
    return "0.1.0-dev.g$hash"
}

function Write-OvovUpdateManifest {
    param([Parameter(Mandatory)][string] $Executable, [Parameter(Mandatory)][string] $Tag,
          [Parameter(Mandatory)][string] $Destination, [string] $Notes = '')
    $manifest = [ordered]@{
        tag = $Tag
        asset = 'OvOvOvertime-windows-x86_64.exe'
        sha256 = (Get-FileHash -LiteralPath $Executable -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    if ($Notes) { $manifest.notes = $Notes }
    $json = $manifest | ConvertTo-Json
    [System.IO.File]::WriteAllText($Destination, $json + [Environment]::NewLine, [System.Text.UTF8Encoding]::new($false))
}
