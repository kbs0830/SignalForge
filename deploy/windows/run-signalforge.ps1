# SignalForge 常駐執行（由工作排程器在開機時啟動；也可以手動執行）
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\windows\run-signalforge.ps1 -Component controller
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\windows\run-signalforge.ps1 -Component tunnel
#
# - controller：HTTP 只綁本機 127.0.0.1:8787（對外只經 Tunnel），CoAP 對區網 0.0.0.0:5684（讓 Pi 連進來）。
# - tunnel：SignalForge 專用的 cloudflared（token 模式），指定 deploy\tunnel\cloudflared.yml，
#   不讀 ~/.cloudflared/config.yml、不裝成 Windows 服務，所以不影響 kbs0830 正式站的 Cloudflared 服務。
# - 程式結束（當掉）就等 5 秒重開；log 在 data\logs\。
# - 機密：DTLS 金鑰與管理 token 在 secrets\controller.env，Tunnel token 在 secrets\tunnel.env；
#   這個腳本只把它們交給程式（環境變數或 --env-file），不寫進 log、不放在命令列。
#
# 注意：這支腳本要存成 UTF-8 with BOM（Windows PowerShell 5.1 才不會把中文當 Big5 讀）。

param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('controller', 'tunnel')]
    [string]$Component
)

$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Set-Location $Repo
$LogDir = Join-Path $Repo 'data\logs'
New-Item -ItemType Directory -Force $LogDir | Out-Null

function Write-RunLog([string]$Text) {
    $line = '{0} [{1}] {2}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $Component, $Text
    Add-Content -Path (Join-Path $LogDir 'run.log') -Value $line -Encoding UTF8
}

if ($Component -eq 'controller') {
    $exe = Join-Path $Repo 'target\release\signalforge-controller.exe'
    $argList = @('--env-file', 'secrets\controller.env')
    $env:SF__COAP__BIND = '0.0.0.0:5684'
} else {
    $exe = Join-Path ${env:ProgramFiles(x86)} 'cloudflared\cloudflared.exe'
    if (-not (Test-Path $exe)) { $exe = (Get-Command cloudflared -ErrorAction Stop).Source }
    $tokenLine = Get-Content (Join-Path $Repo 'secrets\tunnel.env') -Encoding UTF8 |
        Where-Object { $_ -match '^TUNNEL_TOKEN=' } | Select-Object -First 1
    if (-not $tokenLine) { Write-RunLog 'secrets\tunnel.env 裡沒有 TUNNEL_TOKEN，結束'; exit 1 }
    $env:TUNNEL_TOKEN = $tokenLine.Substring('TUNNEL_TOKEN='.Length).Trim()
    $argList = @('--config', 'deploy\tunnel\cloudflared.yml', 'tunnel', '--no-autoupdate', 'run')
}

if (-not (Test-Path $exe)) { Write-RunLog "找不到執行檔：$exe"; exit 1 }

while ($true) {
    $out = Join-Path $LogDir "$Component.log"
    $err = Join-Path $LogDir "$Component.err.log"
    foreach ($f in @($out, $err)) {
        if (Test-Path $f) { Move-Item -Force $f "$f.prev" }
    }
    Write-RunLog "啟動 $exe"
    $p = Start-Process -FilePath $exe -ArgumentList $argList -NoNewWindow -PassThru `
        -RedirectStandardOutput $out -RedirectStandardError $err
    $null = $p.Handle  # 先取 handle，結束後才讀得到 ExitCode
    $p.WaitForExit()
    Write-RunLog ("結束，exit code {0}；5 秒後重開" -f $p.ExitCode)
    Start-Sleep -Seconds 5
}
