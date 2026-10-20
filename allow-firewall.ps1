# 给「加班时长小助手」添加 Windows 防火墙出站放行规则（可选，避免每次启动弹防火墙提示）
# 用法：右键“以管理员身份运行 PowerShell”，然后执行：
#   powershell -ExecutionPolicy Bypass -File allow-firewall.ps1
# 说明：本程序只主动发起出站连接（访问 OA 的 7777 端口），不监听端口，不接收外部连接。

param(
    [string]$Exe = (Join-Path $PSScriptRoot 'dist\加班时长小助手.exe')
)

$ErrorActionPreference = 'Stop'

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Host '需要管理员权限：请右键 PowerShell -> “以管理员身份运行”，再执行本脚本。' -ForegroundColor Yellow
    exit 1
}

if (-not (Test-Path -LiteralPath $Exe)) {
    throw "找不到 exe：$Exe（请先运行 package.ps1，或把 -Exe 参数指向实际路径）"
}
$resolved = (Resolve-Path -LiteralPath $Exe).Path
$name = '加班时长小助手（出站放行）'

Get-NetFirewallRule -DisplayName $name -ErrorAction SilentlyContinue | Remove-NetFirewallRule
New-NetFirewallRule -DisplayName $name -Direction Outbound -Program $resolved -Action Allow -Profile Any -Enabled True | Out-Null

Write-Host "已添加出站放行规则：$name"
Write-Host "程序路径：$resolved"
