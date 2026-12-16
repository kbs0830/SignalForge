# 用真的 Word 開 docx（唯讀）：更新分頁後匯出 PDF，並把各標題所在的頁碼（正文頁碼，封面不算）寫成 json。
# 用法：pwsh -File word_export.ps1 <docx> <pdf> <headings.json>
# 若 Word 已經在跑（使用者開的），直接結束不碰它，結束碼 3。
param([string]$Docx, [string]$Pdf, [string]$Json)
if (Get-Process WINWORD -ErrorAction SilentlyContinue) { Write-Host "Word is running, skipped"; exit 3 }
$word = $null; $doc = $null
try {
    $word = New-Object -ComObject Word.Application
    $word.Visible = $false
    $word.DisplayAlerts = 0
    $doc = $word.Documents.Open((Resolve-Path $Docx).Path, $false, $true)
    $doc.Repaginate()
    $total = $doc.ComputeStatistics(2)
    $map = [ordered]@{}
    foreach ($p in $doc.Paragraphs) {
        $lv = $p.OutlineLevel
        if ($lv -eq 1 -or $lv -eq 2) {
            $t = ($p.Range.Text -replace "[\r\n\a]", "").Trim()
            if ($t.Length -gt 0 -and -not $map.Contains($t)) { $map[$t] = $p.Range.Information(1) }
        }
    }
    $doc.ExportAsFixedFormat((Join-Path (Resolve-Path (Split-Path $Pdf)).Path (Split-Path $Pdf -Leaf)), 17)
    $out = [ordered]@{ total = $total; pages = $map }
    [System.IO.File]::WriteAllText((Join-Path (Resolve-Path (Split-Path $Json)).Path (Split-Path $Json -Leaf)), ($out | ConvertTo-Json -Depth 4), (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "Word pages $total"
} finally {
    if ($doc) { $doc.Close($false) }
    if ($word) { $word.Quit() }
}
