# SignalForge 常駐執行（由工作排程器在開機時啟動；也可以手動執行）
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\windows\run-signalforge.ps1 -Component controller
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\windows\run-signalforge.ps1 -Component tunnel
#   powershell -NoProfile -ExecutionPolicy Bypass -File deploy\windows\run-signalforge.ps1 -Component jaeger
#
# - controller：HTTP 只綁本機 127.0.0.1:8787（對外只經 Tunnel），CoAP 對區網 0.0.0.0:5684（讓 Pi 連進來）。
# - tunnel：SignalForge 專用的 cloudflared（token 模式），指定 deploy\tunnel\cloudflared.yml，
#   不讀 ~/.cloudflared/config.yml、不裝成 Windows 服務，所以不影響 kbs0830 正式站的 Cloudflared 服務。
# - jaeger：看 OpenTelemetry traces（deploy\jaeger\jaeger.yml，全部只聽 127.0.0.1）。執行檔預設在
#   %USERPROFILE%\tools\jaeger-2.23.0\jaeger-2.23.0-windows-amd64\jaeger.exe，可用環境變數 SF_JAEGER_EXE 改。
#   有 Jaeger 時 controller 會設 OTEL_EXPORTER_OTLP_ENDPOINT 把 traces 送過去；沒有就不匯出。
# - 程式結束（當掉）就等 5 秒重開；log 在 data\logs\。
# - 機密：DTLS 金鑰與管理 token 在 secrets\controller.env，Tunnel token 在 secrets\tunnel.env；
#   這個腳本只把它們交給程式（環境變數或 --env-file），不寫進 log、不放在命令列。
#
# 注意：這支腳本要存成 UTF-8 with BOM（Windows PowerShell 5.1 才不會把中文當 Big5 讀）。

param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('controller', 'tunnel', 'jaeger')]
    [string]$Component
)

$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Set-Location $Repo
$LogDir = Join-Path $Repo 'data\logs'
$JaegerExe = if ($env:SF_JAEGER_EXE) { $env:SF_JAEGER_EXE } else {
    Join-Path $env:USERPROFILE 'tools\jaeger-2.23.0\jaeger-2.23.0-windows-amd64\jaeger.exe'
}
New-Item -ItemType Directory -Force $LogDir | Out-Null

# 三個工作排程（controller、jaeger、tunnel）共用 run.log，開機時會同時寫。
# Windows PowerShell 5.1 的 Add-Content 遇到別的行程正在寫同一個檔會丟例外，
# 在 $ErrorActionPreference = 'Stop' 之下整支腳本就結束，程式根本沒被啟動
# （2026-12-16 重開機後 controller 就是這樣沒起來）。
# 所以：寫不進去就等一下重試；重試完還是失敗，只是少一行紀錄，不可以讓腳本停下來。
$RunLogEncoding = New-Object System.Text.UTF8Encoding($true)  # 新檔才寫 BOM，附加時不會重複
function Write-RunLog([string]$Text) {
    $line = '{0} [{1}] {2}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $Component, $Text
    $path = Join-Path $LogDir 'run.log'
    for ($try = 0; $try -lt 40; $try++) {
        try {
            [System.IO.File]::AppendAllText($path, $line + "`r`n", $RunLogEncoding)
            return
        } catch {
            Start-Sleep -Milliseconds (Get-Random -Minimum 20 -Maximum 120)
        }
    }
}

# 沒預期到的錯誤先留一行紀錄再結束，不然工作排程只會顯示結果 0x1，查不到原因。
trap {
    Write-RunLog ('腳本錯誤，結束：{0}' -f $_.Exception.Message)
    exit 1
}

if ($Component -eq 'controller') {
    $exe = Join-Path $Repo 'target\release\signalforge-controller.exe'
    $argList = @('--env-file', 'secrets\controller.env')
    $env:SF__COAP__BIND = '0.0.0.0:5684'
    # 正式站的靜態檔放 data\live-dist（不進版控），開發時 trunk 輸出到 crates\dashboard\dist 不會影響正式站
    $env:SF__SERVER__STATIC_DIR = Join-Path $Repo 'data\live-dist'
    if (Test-Path $JaegerExe) { $env:OTEL_EXPORTER_OTLP_ENDPOINT = 'http://127.0.0.1:4318' }
} elseif ($Component -eq 'jaeger') {
    $exe = $JaegerExe
    $argList = @('--config=file:deploy\jaeger\jaeger.yml')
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

# 上一輪遺留的行程：Stop-ScheduledTask 只會結束這支腳本，它啟動的程式會留著繼續占用埠，
# 新的一輪就綁不上。所以啟動前先清掉「同一個專案的同一個元件」。
# 只認得自己的：controller 看執行檔路徑在本專案的 target\release；tunnel 看命令列有本專案的設定檔，
# 不會動到 kbs0830 正式站的 Cloudflared 服務。
function Stop-Stale {
    $mine = Get-CimInstance Win32_Process | Where-Object {
        if ($Component -eq 'controller') {
            $_.Name -eq 'signalforge-controller.exe' -and $_.ExecutablePath -like (Join-Path $Repo 'target\release\*')
        } elseif ($Component -eq 'jaeger') {
            $_.Name -eq 'jaeger.exe' -and $_.CommandLine -like '*jaeger.yml*'
        } else {
            $_.Name -eq 'cloudflared.exe' -and $_.CommandLine -like '*deploy\tunnel\cloudflared.yml*'
        }
    }
    foreach ($s in $mine) {
        try {
            Stop-Process -Id $s.ProcessId -Force -ErrorAction Stop
            Write-RunLog ("結束上一輪遺留的行程 PID {0}" -f $s.ProcessId)
        } catch {
            Write-RunLog ("無法結束遺留的行程 PID {0}：{1}" -f $s.ProcessId, $_.Exception.Message)
        }
    }
    if ($mine) { Start-Sleep -Seconds 2 }
}

# controller 換版不必重開排程：執行檔被換新（而且 15 秒內沒再變動，避免讀到寫到一半的檔）就自動重開。
# 換版做法：先把執行中的 exe 改名（Windows 允許），再 cargo build --release。
function Test-Updated($proc) {
    if ($Component -ne 'controller') { return $false }
    $item = Get-Item $exe -ErrorAction SilentlyContinue
    if (-not $item) { return $false }
    return ($item.LastWriteTime -gt $proc.StartTime) -and ($item.LastWriteTime -lt (Get-Date).AddSeconds(-15))
}

while ($true) {
    Stop-Stale
    $out = Join-Path $LogDir "$Component.log"
    $err = Join-Path $LogDir "$Component.err.log"
    foreach ($f in @($out, $err)) {
        if (Test-Path $f) { Move-Item -Force $f "$f.prev" }
    }
    Write-RunLog "啟動 $exe"
    $p = Start-Process -FilePath $exe -ArgumentList $argList -NoNewWindow -PassThru `
        -RedirectStandardOutput $out -RedirectStandardError $err
    $null = $p.Handle  # 先取 handle，結束後才讀得到 ExitCode
    while (-not $p.WaitForExit(5000)) {
        if (Test-Updated $p) {
            Write-RunLog '偵測到執行檔已更新，重開'
            Stop-Process -Id $p.Id -Force
            $p.WaitForExit()
            break
        }
    }
    Write-RunLog ("結束，exit code {0}；5 秒後重開" -f $p.ExitCode)
    Start-Sleep -Seconds 5
}
