# 在 Windows 上走完整個監測流程：偵測啟動、標記場景、偵測結束、產生報告。
# 監測對象是改名為 FC26.exe 的本工具負載子行程，不是遊戲，也不會碰到任何遊戲檔案。
#requires -Version 5.1
param([string]$Exe = 'dist/ql-coldram.exe', [string]$Out = 'runs', [switch]$NoHandle)

$ErrorActionPreference = 'Stop'
$SizeMb = 256
$exePath = (Resolve-Path $Exe).Path
$work = Join-Path ([IO.Path]::GetTempPath()) "ql-coldram-flow-$PID"
New-Item -ItemType Directory -Force -Path $work, $Out | Out-Null
$outPath = (Resolve-Path $Out).Path
$fake = Join-Path $work 'FC26.exe'
Copy-Item $exePath $fake
$config = Join-Path $work 'flow.toml'
# 沿用專案設定檔，只縮短遊戲前後的記錄時間
$text = [IO.File]::ReadAllText((Join-Path $PSScriptRoot '../config/coldram.toml'))
$text = $text -replace '(?m)^pre_seconds = \d+', 'pre_seconds = 4' -replace '(?m)^post_seconds = \d+', 'post_seconds = 4'
[IO.File]::WriteAllText($config, $text, (New-Object Text.UTF8Encoding $false))

function Start-Piped([string]$File, [string]$Arguments) {
    $i = New-Object Diagnostics.ProcessStartInfo $File, $Arguments
    $i.UseShellExecute = $false
    $i.RedirectStandardInput = $true
    $i.RedirectStandardOutput = $true
    $i.StandardOutputEncoding = [Text.Encoding]::UTF8
    [Diagnostics.Process]::Start($i)
}
function Send($Process, [string]$Line) { $Process.StandardInput.Write("$Line`n"); $Process.StandardInput.Flush() }

$monitorArgs = "monitor --config `"$config`" --out `"$outPath`" --condition 流程測試 --note 監測對象是測試程式，不是遊戲 --once"
if ($NoHandle) { $monitorArgs += ' --no-handle' }
$monitor = $game = $null
try {
    $monitor = Start-Piped $exePath $monitorArgs
    $log = $monitor.StandardOutput.ReadToEndAsync()
    Start-Sleep 7
    $game = Start-Piped $fake "__workload $SizeMb"
    Send $game 'baseline'
    Start-Sleep 3
    Send $monitor '1'
    Start-Sleep 13
    Send $monitor '3'
    Send $game 'commit'
    Send $game 'touch'
    Start-Sleep 13
    Send $monitor '1'
    Send $game 'free'
    Start-Sleep 13
    Send $game 'exit'
    if (-not $monitor.WaitForExit(25000)) { throw '遊戲結束 25 秒後，監測程式仍未收尾' }
    Write-Host $log.Result
}
finally {
    # 只結束本腳本自己啟動的行程
    foreach ($p in $game, $monitor) { if ($p -and -not $p.HasExited) { $p.Kill(); $p.WaitForExit() } }
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}

$dir = Get-ChildItem $outPath -Directory -Filter '*_FC26' | Sort-Object LastWriteTime | Select-Object -Last 1
$rows = @(Import-Csv (Join-Path $dir.FullName 'samples.csv') -Encoding UTF8)
$game = @($rows | Where-Object phase -eq 'game')
$script:failed = 0
function Check([string]$Name, [bool]$Ok, $Detail) {
    if (-not $Ok) { $script:failed++ }
    Write-Host ("{0}  {1}：{2}" -f $(if ($Ok) { '通過  ' } else { '未通過' }), $Name, $Detail)
}
# 每個場景最後 3 筆的中位數，單位 MiB
function Level([int]$Scene, [string]$Column) {
    $v = @($game | Where-Object scene_index -eq $Scene | Select-Object -Last 3 | ForEach-Object $Column)
    if ($v.Count -ne 3 -or $v -contains 'unavailable') { return $null }
    [double](($v | ForEach-Object { [double]$_ } | Sort-Object)[1]) / 1MB
}

Check '遊戲前樣本' (@($rows | Where-Object phase -eq 'pre').Count -eq 4) "$(@($rows | Where-Object phase -eq 'pre').Count) 筆，預期 4 筆"
Check '遊戲後樣本' (@($rows | Where-Object phase -eq 'post').Count -eq 4) "$(@($rows | Where-Object phase -eq 'post').Count) 筆，預期 4 筆"
Check '遊戲中樣本' ($game.Count -ge 38 -and $game.Count -le 48) "$($game.Count) 筆"
$scenes = ($game | Select-Object -ExpandProperty scene -Unique) -join '、'
Check '場景標記' ($scenes -like '*主選單*比賽中*') $scenes
foreach ($c in 'proc_working_set_bytes', 'proc_private_working_set_bytes', 'proc_private_bytes') {
    $a = Level 1 $c; $b = Level 2 $c; $d = Level 3 $c
    $ok = $null -ne $a -and $null -ne $b -and $null -ne $d -and
        [Math]::Abs($b - $a - $SizeMb) -le 17 -and [Math]::Abs($d - $a) -le 17
    Check $c $ok ("第 1 次主選單 {0:N1}、比賽中 {1:N1}、第 2 次主選單 {2:N1} MiB" -f $a, $b, $d)
}
$cross = @($game | Where-Object chk_pdh_working_set_bytes -ne 'unavailable').Count
if ($NoHandle) {
    Check '不開啟行程時不提供對照值' ($cross -eq 0) "$cross 筆"
    Check '不開啟行程時 CPU 為 unavailable' (@($game | Where-Object proc_cpu_pct -ne 'unavailable').Count -eq 0) 'proc_cpu_pct'
}
else {
    Check '雙來源對照有資料' ($cross -ge $game.Count - 3) "$cross / $($game.Count) 筆"
}
foreach ($f in 'report.html', 'run.json', 'meta.json', 'events.jsonl') {
    Check "產生 $f" (Test-Path (Join-Path $dir.FullName $f)) $dir.Name
}
if ($script:failed) { Write-Host "$script:failed 項未通過"; exit 1 }
Write-Host '流程測試全部通過'
