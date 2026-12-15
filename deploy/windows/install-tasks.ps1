# 註冊兩個開機自動啟動的排程工作（要用「系統管理員」身分的 PowerShell 執行一次）：
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\windows\install-tasks.ps1
#
# - SignalForge-Controller、SignalForge-Tunnel：開機時以目前使用者身分執行（S4U，不必登入、不存密碼），
#   一般權限（不提權），當掉由 run-signalforge.ps1 自己重開。
# - 只新增這兩個工作，不動 kbs0830 正式站的 Cloudflared 服務或其他排程。
# - 移除：Unregister-ScheduledTask -TaskName SignalForge-Controller,SignalForge-Tunnel -Confirm:$false
#
# 注意：這支腳本要存成 UTF-8 with BOM（Windows PowerShell 5.1 才不會把中文當 Big5 讀）。

$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$Runner = Join-Path $PSScriptRoot 'run-signalforge.ps1'
$User = "$env:USERDOMAIN\$env:USERNAME"

$principal = New-ScheduledTaskPrincipal -UserId $User -LogonType S4U -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew `
    -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1) -StartWhenAvailable

foreach ($c in @('controller', 'tunnel')) {
    $name = if ($c -eq 'controller') { 'SignalForge-Controller' } else { 'SignalForge-Tunnel' }
    $trigger = New-ScheduledTaskTrigger -AtStartup
    # tunnel 晚 20 秒，等 controller 起來
    if ($c -eq 'tunnel') { $trigger.Delay = 'PT20S' }
    $action = New-ScheduledTaskAction -Execute 'powershell.exe' -WorkingDirectory $Repo `
        -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$Runner`" -Component $c"
    Register-ScheduledTask -TaskName $name -Description "SignalForge $c（開機自動啟動）" `
        -Principal $principal -Trigger $trigger -Action $action -Settings $settings -Force | Out-Null
    Write-Host "已註冊 $name"
}

Write-Host '完成。立刻啟動（不用重開機）：Start-ScheduledTask -TaskName SignalForge-Controller; Start-ScheduledTask -TaskName SignalForge-Tunnel'
