//! 唯讀防護：原始碼與執行檔都不得出現會改變其他行程或系統的 API。
//! 這個測試失敗時，請檢討程式，不要放寬清單。

use std::fs;
use std::path::Path;

/// 能讀寫他人記憶體、注入、清空工作集、修改系統或載入驅動的 API 與權限。
const FORBIDDEN: &[&str] = &[
    "ReadProcessMemory",
    "WriteProcessMemory",
    "NtReadVirtualMemory",
    "NtWriteVirtualMemory",
    "VirtualAllocEx",
    "VirtualProtectEx",
    "VirtualFreeEx",
    "VirtualQueryEx",
    "CreateRemoteThread",
    "NtCreateThreadEx",
    "QueueUserAPC",
    "SetWindowsHookEx",
    "SetWinEventHook",
    "GetThreadContext",
    "SetThreadContext",
    "SuspendThread",
    "NtSuspendProcess",
    "DebugActiveProcess",
    "MiniDumpWriteDump",
    "EmptyWorkingSet",
    "SetProcessWorkingSetSize",
    "SetSystemFileCacheSize",
    "NtSetSystemInformation",
    "OfferVirtualMemory",
    "DiscardVirtualMemory",
    "SetProcessInformation",
    "SetPriorityClass",
    "SetProcessAffinityMask",
    "AssignProcessToJobObject",
    "SetInformationJobObject",
    "AdjustTokenPrivileges",
    "NtLoadDriver",
    "CreateServiceW",
    "StartServiceW",
    "RegSetValue",
    "RegCreateKey",
    "GetAsyncKeyState",
    "GetRawInputData",
];

/// 只允許 QUERY_LIMITED 與 SYNCHRONIZE，其餘存取權一律禁止。
const FORBIDDEN_RIGHTS: &[&str] = &[
    "PROCESS_VM_READ",
    "PROCESS_VM_WRITE",
    "PROCESS_VM_OPERATION",
    "PROCESS_ALL_ACCESS",
    "PROCESS_SET_QUOTA",
    "PROCESS_SET_INFORMATION",
    "PROCESS_SET_LIMITED_INFORMATION",
    "PROCESS_CREATE_THREAD",
    "PROCESS_DUP_HANDLE",
    "PROCESS_SUSPEND_RESUME",
    "PROCESS_TERMINATE",
    "PROCESS_QUERY_INFORMATION",
    "GENERIC_READ",
    "GENERIC_WRITE",
];

fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push((p.display().to_string(), fs::read_to_string(&p).unwrap()));
        }
    }
}

#[test]
fn source_has_no_mutating_api() {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    assert!(files.len() >= 10);
    for (name, text) in &files {
        // 只檢查程式碼，說明文字可以提到這些名稱
        let code: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        for f in FORBIDDEN.iter().chain(FORBIDDEN_RIGHTS) {
            assert!(!code.contains(f), "{name} 出現禁止項目 {f}");
        }
    }
    let opens: usize = files.iter().map(|(_, t)| t.matches("OpenProcess(").count()).sum();
    assert_eq!(opens, 2, "OpenProcess 只能出現在 win/process.rs 的兩處");
}

/// 直接檢查編譯後的執行檔。匯入函式名稱以 ASCII 存在 PE 匯入表中。
#[cfg(windows)]
#[test]
fn binary_does_not_import_mutating_api() {
    let exe = fs::read(env!("CARGO_BIN_EXE_ql-coldram")).unwrap();
    let text = String::from_utf8_lossy(&exe);
    let has = |s: &str| text.contains(s);
    assert!(has("GetProcessMemoryInfo"), "檢查方式失效：連已知匯入都找不到");
    for f in FORBIDDEN {
        assert!(!has(f), "執行檔匯入了禁止的 API：{f}");
    }
}
