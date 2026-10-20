# Embedded updater. Paths and metadata arrive as environment values, never executable text.
param([switch] $NoDialog)
$ErrorActionPreference = 'Stop'
$target = $env:OVOV_UPDATE_TARGET
$staged = $env:OVOV_UPDATE_STAGED
$expectedHash = $env:OVOV_UPDATE_SHA256
$expectedVersion = $env:OVOV_UPDATE_CURRENT_VERSION
$workingDirectory = $env:OVOV_UPDATE_WORKING_DIRECTORY
$ready = $env:OVOV_UPDATE_READY
$workspace = $PSScriptRoot
$health = Join-Path $workspace 'app-ready'
$log = Join-Path $workspace 'install.log'
$backup = $null
$parentExited = $false
$replacementLaunched = $false
$updateMutex = $null
$lockHeld = $false
$newProcess = $null

function Write-UpdateLog([string]$message) {
    Add-Content -LiteralPath $log -Value ((Get-Date -Format o) + ' ' + $message) -Encoding UTF8
}
function Get-UpdateFileHash([string]$path) {
    $algorithm = [Security.Cryptography.SHA256]::Create()
    $stream = [IO.File]::OpenRead($path)
    try { return [BitConverter]::ToString($algorithm.ComputeHash($stream)).Replace('-', '') }
    finally { $stream.Dispose(); $algorithm.Dispose() }
}
function Assert-UpdateHash {
    if ((Get-UpdateFileHash $staged) -ine $expectedHash) { throw 'Update SHA-256 verification failed.' }
}
function Move-WithRetry([string]$source, [string]$destination) {
    for ($attempt = 0; $attempt -lt 50; $attempt++) {
        try { Move-Item -LiteralPath $source -Destination $destination -ErrorAction Stop; return }
        catch { if ($attempt -eq 49) { throw }; Start-Sleep -Milliseconds 200 }
    }
}
try {
    if (-not [IO.Path]::IsPathRooted($target) -or -not [IO.Path]::IsPathRooted($staged)) { throw 'Invalid update paths' }
    if ([IO.Path]::GetFullPath($workspace) -ne [IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($staged))) { throw 'Update payload must be in the helper directory' }
    if ([IO.Path]::GetFullPath($ready) -ne (Join-Path $workspace 'ready')) { throw 'Invalid ready path' }
    if (-not [IO.Path]::IsPathRooted($workingDirectory) -or -not (Test-Path -LiteralPath $workingDirectory -PathType Container)) { throw 'Original working directory is unavailable' }
    if ($expectedHash -notmatch '^[a-fA-F0-9]{64}$' -or -not $expectedVersion) { throw 'Invalid update metadata' }
    if (-not (Test-Path -LiteralPath $target -PathType Leaf)) { throw 'Existing application is missing' }
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $identity = [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes([IO.Path]::GetFullPath($target).ToUpperInvariant()))).Replace('-', '') }
    finally { $sha.Dispose() }
    $updateMutex = New-Object Threading.Mutex($false, ('Local\OvOvOvertimeUpdate-' + $identity))
    try { $lockHeld = $updateMutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $lockHeld = $true }
    if (-not $lockHeld) { throw 'Another instance is already updating this application. Try again after it finishes.' }
    if ([Diagnostics.FileVersionInfo]::GetVersionInfo($target).ProductVersion -cne $expectedVersion) {
        throw 'The executable on disk has changed since this instance started. Close this instance and reopen the application before updating.'
    }
    $originalHash = (Get-UpdateFileHash $target)
    $parentIdValue = 0
    if (-not [int]::TryParse($env:OVOV_UPDATE_PARENT, [ref]$parentIdValue) -or $parentIdValue -le 0) { throw 'Invalid parent process' }
    $parentProcess = [Diagnostics.Process]::GetProcessById($parentIdValue)
    $null = $parentProcess.Handle
    Assert-UpdateHash
    [IO.File]::WriteAllText($ready, 'ready')
    if (-not $parentProcess.WaitForExit(60000)) { throw 'The application did not close within 60 seconds. Update cancelled.' }
    $parentExited = $true
    $parentProcess.Dispose()
    Assert-UpdateHash
    if ((Get-UpdateFileHash $target) -cne $originalHash) { throw 'The executable on disk changed while waiting. Update cancelled.' }
    $backup = $target + '.ovov-backup-' + [guid]::NewGuid().ToString('N')
    Move-WithRetry $target $backup
    Move-WithRetry $staged $target
    if ((Get-UpdateFileHash $target) -ine $expectedHash) { throw 'Installed file checksum verification failed' }
    $env:OVOV_UPDATE_HEALTH_FILE = $health
    $newProcess = Start-Process -FilePath $target -WorkingDirectory $workingDirectory -PassThru -ErrorAction Stop
    $healthClock = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Test-Path -LiteralPath $health -PathType Leaf)) {
        if ($newProcess.HasExited) { throw 'The new application exited before completing initialization.' }
        if ($healthClock.Elapsed.TotalSeconds -ge 30) { throw 'The new application did not confirm successful initialization within 30 seconds.' }
        Start-Sleep -Milliseconds 100
    }
    if ($newProcess.HasExited) { throw 'The new application exited during initialization.' }
    $replacementLaunched = $true
    try { Write-UpdateLog ('Updated application initialized, PID ' + $newProcess.Id) } catch {}
    try { Remove-Item -LiteralPath $backup -Force -ErrorAction Stop } catch { try { Write-UpdateLog ('Backup retained: ' + $backup) } catch {} }
    foreach ($temporaryFile in @($ready, $health, $staged, (Join-Path $workspace 'install.ps1'), $log)) {
        if (Test-Path -LiteralPath $temporaryFile) { Remove-Item -LiteralPath $temporaryFile -Force -ErrorAction SilentlyContinue }
    }
    # Non-recursive: remove only our own now-empty staging directory.
    Remove-Item -LiteralPath $workspace -ErrorAction SilentlyContinue
    exit 0
} catch {
    $failure = $_.Exception.Message
    try { Write-UpdateLog $failure } catch {}
    if ($newProcess -and -not $replacementLaunched) {
        try { if (-not $newProcess.HasExited) { $newProcess.Kill(); $null = $newProcess.WaitForExit(10000) } } catch {}
    }
    Remove-Item Env:OVOV_UPDATE_HEALTH_FILE -ErrorAction SilentlyContinue
    if ($backup -and (Test-Path -LiteralPath $backup -PathType Leaf)) {
        try {
            if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Force -ErrorAction Stop }
            Move-WithRetry $backup $target
            try { Write-UpdateLog 'Previous executable restored.' } catch {}
        } catch {
            $failure += ([Environment]::NewLine + 'Rollback failed: ' + $_.Exception.Message + [Environment]::NewLine + 'Backup: ' + $backup)
            try { Write-UpdateLog $failure } catch {}
        }
    }
    if ($parentExited -and (-not $backup -or -not (Test-Path -LiteralPath $backup)) -and (Test-Path -LiteralPath $target)) {
        try { Start-Process -FilePath $target -WorkingDirectory $workingDirectory -ErrorAction Stop | Out-Null } catch {}
    }
    # Before the parent closes it can display the startup error itself, without a modal helper.
    if ($parentExited -and -not $NoDialog) {
        try {
            Add-Type -AssemblyName System.Windows.Forms
            [Windows.Forms.MessageBox]::Show(('Update failed: ' + $failure + [Environment]::NewLine + 'Log: ' + $log), 'OvOvOvertime update', 'OK', 'Error') | Out-Null
        } catch {}
    }
    exit 1
} finally {
    if ($lockHeld) { $updateMutex.ReleaseMutex() }
    if ($updateMutex) { $updateMutex.Dispose() }
}
