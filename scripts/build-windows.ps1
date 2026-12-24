# 在 Windows 11 x64 上建置並測試。
# 需要：rustup（https://rustup.rs）與 Visual Studio Build Tools 的「使用 C++ 的桌面開發」
#requires -Version 5.1
param([switch]$SkipSelftest)

$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

function Invoke-Checked([string]$Exe, [string[]]$Arguments) {
    & $Exe @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Exe $($Arguments -join ' ') 失敗，結束代碼 $LASTEXITCODE" }
}

$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
# 靜態連結 C 執行階段，目標電腦不需安裝 VC++ 可轉散發套件；/Brepro 去除時間戳記
$env:RUSTFLAGS = "-C target-feature=+crt-static -C link-arg=/Brepro --remap-path-prefix=$((Get-Location).Path)=/src --remap-path-prefix=$cargoHome=/cargo"

Invoke-Checked 'cargo' @('test', '--workspace', '--locked')
Invoke-Checked 'cargo' @('build', '--release', '--locked', '-p', 'ql-coldram')

New-Item -ItemType Directory -Force -Path 'dist' | Out-Null
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
Copy-Item (Join-Path $targetDir 'release/ql-coldram.exe') 'dist/ql-coldram.exe' -Force
$hash = (Get-FileHash 'dist/ql-coldram.exe' -Algorithm SHA256).Hash.ToLower()
Set-Content -Path 'dist/SHA256SUMS.txt' -Value "$hash  ql-coldram.exe" -Encoding ascii
Write-Host "已建置 dist/ql-coldram.exe，SHA256 $hash"

if (-not $SkipSelftest) {
    Invoke-Checked './dist/ql-coldram.exe' @('doctor')
    Invoke-Checked './dist/ql-coldram.exe' @('selftest')
}
