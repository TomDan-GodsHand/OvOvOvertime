# Isolated Windows updater integration tests. No real application, network, tags or releases.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$projectRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$fixtureRoot = Join-Path $projectRoot ('target/updater-tests-' + [guid]::NewGuid().ToString('N'))
$windowsPowerShell = Join-Path $env:SystemRoot 'System32/WindowsPowerShell/v1.0/powershell.exe'
$compiler = Join-Path $env:SystemRoot 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
$processes = New-Object 'Collections.Generic.List[Diagnostics.Process]'
function Assert-Test([bool]$Condition, [string]$Message) { if (-not $Condition) { throw $Message } }
function Compile-Fixture([string]$Name, [string]$Version, [string]$Body) {
    $source = Join-Path $fixtureRoot ($Name + '.cs')
    $output = Join-Path $fixtureRoot ($Name + '.exe')
    $code = 'using System; using System.IO; using System.Threading; using System.Diagnostics; using System.Reflection; ' +
        '[assembly: AssemblyInformationalVersion("' + $Version + '")] public class Program { public static int Main() { ' + $Body + ' } }'
    [IO.File]::WriteAllText($source, $code)
    & $compiler /nologo /target:winexe /platform:x64 ('/out:' + $output) $source
    if ($LASTEXITCODE -ne 0) { throw 'Could not compile isolated updater fixture' }
    return $output
}
function Start-Case([string]$Name, [string]$Payload, [string]$SharedTarget = '', [string]$Version = 'v1.0.0', [switch]$WrongHash) {
    $directory = Join-Path $fixtureRoot $Name
    $staging = Join-Path $directory 'staging'
    $working = Join-Path $directory 'original cwd'
    New-Item -ItemType Directory -Path $staging, $working -Force | Out-Null
    $target = if ($SharedTarget) { $SharedTarget } else { Join-Path $directory ('app ' + [char]0x4e2d + [char]0x6587 + ' space.exe') }
    # Rust canonicalize() returns a verbatim Windows path; exercise that exact form too.
    if (-not $SharedTarget) { $target = ([string][char]92 + [char]92 + '?' + [char]92) + $target; Copy-Item -LiteralPath $script:oldBinary -Destination $target }
    $staged = Join-Path $staging 'OvOvOvertime-windows-x86_64.exe'
    Copy-Item -LiteralPath $Payload -Destination $staged
    $scriptFile = Join-Path $staging 'install.ps1'
    Copy-Item -LiteralPath (Join-Path $projectRoot 'src/update_installer.ps1') -Destination $scriptFile
    $dummyInfo = New-Object Diagnostics.ProcessStartInfo
    $dummyInfo.FileName = $windowsPowerShell
    $dummyInfo.Arguments = '-NoLogo -NoProfile -NonInteractive -Command "Start-Sleep -Seconds 45"'
    $dummyInfo.UseShellExecute = $false
    $dummyInfo.CreateNoWindow = $true
    $dummy = [Diagnostics.Process]::Start($dummyInfo)
    $processes.Add($dummy)
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = $windowsPowerShell
    $start.Arguments = '-NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + $scriptFile + '" -NoDialog'
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $values = @{
        OVOV_UPDATE_PARENT = $dummy.Id.ToString()
        OVOV_UPDATE_TARGET = $target
        OVOV_UPDATE_STAGED = $staged
        OVOV_UPDATE_SHA256 = if ($WrongHash) { '0' * 64 } else { (Get-FileHash -LiteralPath $staged -Algorithm SHA256).Hash }
        OVOV_UPDATE_CURRENT_VERSION = $Version
        OVOV_UPDATE_WORKING_DIRECTORY = $working
        OVOV_UPDATE_READY = (Join-Path $staging 'ready')
        OVOV_UPDATE_TEST_CWD_FILE = (Join-Path $directory 'cwd.txt')
    }
    foreach ($key in $values.Keys) { $start.EnvironmentVariables[$key] = $values[$key] }
    $helper = [Diagnostics.Process]::Start($start)
    $processes.Add($helper)
    return @{ helper = $helper; parent = $dummy; target = $target; staging = $staging; working = $working; directory = $directory }
}
function Wait-Ready($Case) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Test-Path -LiteralPath (Join-Path $Case.staging 'ready'))) {
        if ($Case.helper.HasExited) {
            $detail = Get-Content -LiteralPath (Join-Path $Case.staging 'install.log') -Raw -ErrorAction SilentlyContinue
            throw ('Helper exited before ready: ' + $detail)
        }
        if ($clock.Elapsed.TotalSeconds -gt 15) { throw 'Timed out waiting for helper ready' }
        Start-Sleep -Milliseconds 50
    }
}
function Wait-Helper($Case, [int]$ExitCode) {
    Assert-Test ($Case.helper.WaitForExit(20000)) 'Helper did not finish'
    if ($Case.helper.ExitCode -ne $ExitCode) {
        $detail = Get-Content -LiteralPath (Join-Path $Case.staging 'install.log') -Raw -ErrorAction SilentlyContinue
        throw ('Unexpected helper exit: ' + $Case.helper.ExitCode + ' ' + $detail)
    }
}
New-Item -ItemType Directory -Path $fixtureRoot -Force | Out-Null
try {
    $script:oldBinary = Compile-Fixture 'old' 'v1.0.0' 'return 0;'
    $good = Compile-Fixture 'good' 'v1.1.0' 'File.WriteAllText(Environment.GetEnvironmentVariable("OVOV_UPDATE_TEST_CWD_FILE"), Environment.CurrentDirectory + "\n" + Process.GetCurrentProcess().Id); File.WriteAllText(Environment.GetEnvironmentVariable("OVOV_UPDATE_HEALTH_FILE"), "ready"); Thread.Sleep(2000); return 0;'
    $bad = Compile-Fixture 'crashes' 'v1.1.0' 'return 17;'
    $oldHash = (Get-FileHash -LiteralPath $script:oldBinary -Algorithm SHA256).Hash
    $goodHash = (Get-FileHash -LiteralPath $good -Algorithm SHA256).Hash

    $success = Start-Case 'successful update' $good
    Wait-Ready $success
    $contender = Start-Case 'concurrent update' $good -SharedTarget $success.target
    Wait-Helper $contender 1
    Assert-Test ((Get-Content -LiteralPath (Join-Path $contender.staging 'install.log') -Raw) -match 'Another instance') 'Concurrent update was not refused'
    Assert-Test ((Get-FileHash -LiteralPath $success.target -Algorithm SHA256).Hash -eq $oldHash) 'Target changed before parent exit'
    $success.parent.Kill(); $success.parent.WaitForExit()
    Wait-Helper $success 0
    Assert-Test ((Get-FileHash -LiteralPath $success.target -Algorithm SHA256).Hash -eq $goodHash) 'Successful update installed wrong bytes'
    $cwdRecord = Get-Content -LiteralPath (Join-Path $success.directory 'cwd.txt')
    Assert-Test ($cwdRecord[0] -eq $success.working) 'Restart changed the original working directory'
    try { $appProcess = [Diagnostics.Process]::GetProcessById([int]$cwdRecord[1]); $processes.Add($appProcess); $null = $appProcess.WaitForExit(5000) } catch {}

    $rollback = Start-Case 'early startup failure' $bad
    Wait-Ready $rollback
    $rollback.parent.Kill(); $rollback.parent.WaitForExit()
    Wait-Helper $rollback 1
    Assert-Test ((Get-FileHash -LiteralPath $rollback.target -Algorithm SHA256).Hash -eq $oldHash) 'Startup failure did not restore old executable'
    Assert-Test ((Get-Content -LiteralPath (Join-Path $rollback.staging 'install.log') -Raw) -match 'Previous executable restored') 'Rollback log missing'

    $tampered = Start-Case 'checksum failure' $good -WrongHash
    Wait-Helper $tampered 1
    Assert-Test ((Get-FileHash -LiteralPath $tampered.target -Algorithm SHA256).Hash -eq $oldHash) 'Checksum failure modified the old executable'
    Assert-Test (-not $tampered.parent.HasExited) 'Checksum failure closed the parent'

    $stale = Start-Case 'stale instance' $good -Version 'v0.9.0'
    Wait-Helper $stale 1
    Assert-Test ((Get-Content -LiteralPath (Join-Path $stale.staging 'install.log') -Raw) -match 'executable on disk has changed') 'Stale instance was not refused'
    Assert-Test ((Get-FileHash -LiteralPath $stale.target -Algorithm SHA256).Hash -eq $oldHash) 'Stale instance modified the target'
    Write-Host 'Updater integration passed: replacement, Unicode paths, original cwd, concurrent exclusion, startup rollback, checksum and stale-instance refusal.'
} finally {
    foreach ($ownedProcess in $processes) {
        try { if (-not $ownedProcess.HasExited) { $ownedProcess.Kill(); $null = $ownedProcess.WaitForExit(5000) }; $ownedProcess.Dispose() } catch {}
    }
    # Check the exact generated location before removing this disposable test tree.
    if ([IO.Path]::GetFullPath($fixtureRoot).StartsWith((Join-Path $projectRoot 'target/updater-tests-'), [StringComparison]::OrdinalIgnoreCase)) {
        Remove-Item -LiteralPath $fixtureRoot -Recurse -Force
    }
}
