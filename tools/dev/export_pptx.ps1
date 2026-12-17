# 用真的 PowerPoint 把 pptx 每頁匯出成 PNG（s01.png、s02.png…），給人或模型逐頁看版面。
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\dev\export_pptx.ps1 -Pptx <pptx 路徑> -OutDir <輸出資料夾>
#
# 注意：
# - 執行前先確認使用者沒有開著 PowerPoint：Get-Process POWERPNT -ErrorAction SilentlyContinue
#   有開著就不要動（結尾會 Quit，會把使用者開著的視窗一起關掉）。
# - 路徑要是絕對路徑，PowerPoint COM 不吃相對路徑。
# - 這支腳本要存成 UTF-8 with BOM（Windows PowerShell 5.1 才不會把中文當 Big5 讀）。
param(
    [Parameter(Mandatory = $true)][string]$Pptx,
    [Parameter(Mandatory = $true)][string]$OutDir
)

$ErrorActionPreference = 'Stop'
if (Get-Process POWERPNT -ErrorAction SilentlyContinue) {
    Write-Error 'PowerPoint 已經開著，先請使用者關閉再執行（這支腳本結束時會 Quit）'
    exit 2
}
$Pptx = (Resolve-Path $Pptx).Path
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path

$ppt = $null
$pres = $null
try {
    $ppt = New-Object -ComObject PowerPoint.Application
    $pres = $ppt.Presentations.Open($Pptx, -1, 0, 0)  # 唯讀、無標題、不開視窗
    for ($i = 1; $i -le $pres.Slides.Count; $i++) {
        $pres.Slides.Item($i).Export((Join-Path $OutDir ('s{0:00}.png' -f $i)), 'PNG', 1600, 900)
    }
    '投影片頁數：' + $pres.Slides.Count
} finally {
    if ($pres) { $pres.Close() }
    if ($ppt) { $ppt.Quit() }
}
