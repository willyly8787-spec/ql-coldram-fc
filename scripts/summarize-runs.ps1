# 把紀錄的可信度檢查與指標範圍印在主控台，方便直接在建置日誌中檢視。
#requires -Version 5.1
param([Parameter(Mandatory)][string]$Runs)

foreach ($dir in Get-ChildItem $Runs -Directory) {
    Write-Host "`n===== $($dir.Name)"
    $run = Get-Content (Join-Path $dir.FullName 'run.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    Write-Host "$($run.meta.host.os)；遊戲磁碟 $($run.meta.game.disk_number)，固態 $($run.meta.game.disk_is_ssd)；ETW $($run.meta.etw_enabled)"
    foreach ($c in $run.quality.checks) { Write-Host "[$($c.status)] $($c.title)：$($c.detail)" }
    $rows = @(Import-Csv (Join-Path $dir.FullName 'samples.csv') -Encoding UTF8)
    foreach ($col in $rows[0].PSObject.Properties.Name | Select-Object -Skip 7) {
        $v = @($rows | ForEach-Object $col | Where-Object { $_ -and $_ -ne 'unavailable' } | ForEach-Object { [double]$_ } | Sort-Object)
        $text = if ($v.Count) { '最小 {0:G6}，中位數 {1:G6}，最大 {2:G6}' -f $v[0], $v[[int][Math]::Floor($v.Count / 2)], $v[-1] } else { 'unavailable' }
        Write-Host ("{0,-36}{1,4}/{2}  {3}" -f $col, $v.Count, $rows.Count, $text)
    }
    Get-Content (Join-Path $dir.FullName 'events.jsonl') -Encoding UTF8 | Where-Object { $_ -match '"kind":"(warning|missed_ticks|process_)' } | ForEach-Object { Write-Host $_ }
}
