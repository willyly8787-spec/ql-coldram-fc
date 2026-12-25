# QL-ColdRAM FC Research v0.1

EA SPORTS FC26 與 FC27 的唯讀記憶體監測工具，Rust 原生開發，目標平台為 Windows 11 x64。

研究問題：遊戲記憶體從 6 GB 增加到 8 GB，場景結束後仍維持高占用時，能否在保留資料完整性與遊戲效能的條件下，降低實體記憶體占用？

v0.1 只負責量測，並驗證量測是否可信。它不回收記憶體，也不修改任何東西。

## 目前狀態

| 項目 | 狀態 |
|---|---|
| 核心分析邏輯（統計、分段、報告、比較） | 已測試，32 項自動測試通過 |
| Windows 採集層 | 在 Windows Server 2025 上，自我測試 19 項與完整流程測試通過 |
| Windows 11 實機準確度 | **尚未驗證**。上面的 Server 與 Windows 11 24H2 組建編號相同（26100），但不能取代實機 |
| GPU 與 Memory Compression | **尚未驗證**，測試主機沒有 GPU，也沒有 Memory Compression 行程 |
| FC26、FC27 實測 | **尚未進行**，本專案目前沒有任何遊戲數據 |

每次更新程式，GitHub Actions 都會在多台獨立的 Windows 主機上重跑這些測試。測試對象是本工具自己的已知負載，不是遊戲。請先在你的 Windows 11 執行 `selftest`，沒有「未通過」再開始記錄遊戲。

## 快速開始

```powershell
.\ql-coldram.exe doctor      # 這台電腦能取得哪些指標
.\ql-coldram.exe selftest    # 以已知負載驗證量測，約 1 分鐘
.\ql-coldram.exe monitor --condition "基準" --tag game_version=填入版本
```

`monitor` 會等待 `FC26.exe` 或 `FC27.exe` 啟動。遊戲中按 Ctrl+Alt+數字標記場景，遊戲結束後自動產生報告。

## 文件

- [操作說明](docs/操作說明.md)
- [研究報告](docs/研究報告.md)：Windows 記憶體管理機制，以及哪些能做、只能推測、做不到
- [後續實驗計畫](docs/實驗計畫.md)
- [範例報告](docs/範例_合成資料報告.html)、[範例比較](docs/範例_合成資料比較.html)：只用來展示版面，數值由程式產生，不是實測

## 建置

在 Windows 11 上（需要 [rustup](https://rustup.rs) 與 Visual Studio Build Tools 的「使用 C++ 的桌面開發」）：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
```

這個腳本會依序測試、建置，再執行 `doctor` 與 `selftest`。

在 Ubuntu 上交叉編譯，`dist/ql-coldram.exe` 就是這樣產生的：

```bash
sudo apt install gcc-mingw-w64-x86-64
scripts/build-linux-cross.sh
```

工具鏈版本固定在 `rust-toolchain.toml`，相依套件固定在 `Cargo.lock`。以同一套工具鏈在兩個不同資料夾建置，產生的檔案 SHA256 完全相同。兩種建置方式使用不同的連結器，彼此的雜湊不會相同。

## 唯讀保證如何落實

- 開啟遊戲行程時只要求 `PROCESS_QUERY_LIMITED_INFORMATION` 與 `SYNCHRONIZE`，後者只用來得知行程結束。兩者都不能讀寫對方記憶體。
- `--no-handle` 模式完全不開啟遊戲行程，只讀系統效能計數器。
- 不開啟任何遊戲檔案。查詢遊戲所在磁碟時，存取權為 0，只能取得裝置屬性。
- `crates/monitor/tests/readonly_guard.rs` 會檢查原始碼與編譯後的執行檔，出現讀寫他人記憶體、注入、清空工作集、載入驅動等 API 時測試就會失敗。

## 專案結構

```
crates/core      資料模型、統計、報告、比較；不含系統呼叫與 unsafe
crates/monitor   命令列程式；src/win 是唯一呼叫 Windows API 的地方
config           預設設定檔
scripts          建置、流程測試與紀錄摘要腳本
docs             文件
dist             已建置的執行檔與 SHA256
```
