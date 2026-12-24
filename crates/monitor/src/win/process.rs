//! 行程列舉與唯讀查詢。
//!
//! 只使用 PROCESS_QUERY_LIMITED_INFORMATION 與 PROCESS_SYNCHRONIZE。
//! 兩者都不能讀取或寫入對方的記憶體。

use super::{from_wide, last_error};
use ql_coldram_core::model::{Code, Reason};
use std::mem::size_of;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::ProcessStatus::*;
use windows_sys::Win32::System::Threading::*;

pub struct Entry {
    pub pid: u32,
    pub exe: String,
}

struct Snapshot(HANDLE);

impl Drop for Snapshot {
    fn drop(&mut self) {
        // SAFETY: 控制代碼由 CreateToolhelp32Snapshot 取得，只關閉一次。
        unsafe { CloseHandle(self.0) };
    }
}

fn snapshot(flags: u32) -> Option<Snapshot> {
    // SAFETY: 無指標參數。
    let h = unsafe { CreateToolhelp32Snapshot(flags, 0) };
    (h != INVALID_HANDLE_VALUE).then_some(Snapshot(h))
}

/// 列出執行中的行程，不需要開啟任何行程。執行緒數為 0 代表已結束但尚未回收。
pub fn list() -> Option<Vec<Entry>> {
    let s = snapshot(TH32CS_SNAPPROCESS)?;
    let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut out = Vec::new();
    // SAFETY: e.dwSize 已設定，快照控制代碼有效。
    let mut ok = unsafe { Process32FirstW(s.0, &mut e) };
    while ok != 0 {
        if e.cntThreads > 0 {
            out.push(Entry { pid: e.th32ProcessID, exe: from_wide(&e.szExeFile) });
        }
        // SAFETY: 同上。
        ok = unsafe { Process32NextW(s.0, &mut e) };
    }
    Some(out)
}

/// 某行程目前的執行緒編號，供 ETW 事件歸屬使用。
pub fn threads_of(pid: u32) -> Vec<u32> {
    let Some(s) = snapshot(TH32CS_SNAPTHREAD) else { return Vec::new() };
    let mut e = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
    let mut out = Vec::new();
    // SAFETY: 同 list。
    let mut ok = unsafe { Thread32First(s.0, &mut e) };
    while ok != 0 {
        if e.th32OwnerProcessID == pid {
            out.push(e.th32ThreadID);
        }
        // SAFETY: 同上。
        ok = unsafe { Thread32Next(s.0, &mut e) };
    }
    out
}

pub struct Memory {
    pub working_set: u64,
    /// 舊版 Windows 沒有這個欄位
    pub private_working_set: Option<u64>,
    pub private_bytes: u64,
    pub page_faults: u32,
}

pub struct Process {
    h: HANDLE,
}

impl Process {
    pub fn open(pid: u32) -> Result<Process, Reason> {
        Self::open_with(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE)
            .or_else(|_| Self::open_with(pid, PROCESS_QUERY_LIMITED_INFORMATION))
    }

    pub(super) fn open_with(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Result<Process, Reason> {
        // SAFETY: 無指標參數；回傳空值代表失敗。
        let h = unsafe { OpenProcess(access, 0, pid) };
        if h.is_null() {
            return Err(last_error("OpenProcess"));
        }
        Ok(Process { h })
    }

    /// None 代表無法等待，須改由行程清單判斷。
    /// 反作弊驅動可以讓開啟成功但移除部分權限，因此以實際呼叫結果為準，不以開啟時要求的權限為準。
    pub fn exited(&self) -> Option<bool> {
        // SAFETY: h 有效；沒有 SYNCHRONIZE 時會回傳 WAIT_FAILED。
        match unsafe { WaitForSingleObject(self.h, 0) } {
            WAIT_OBJECT_0 => Some(true),
            WAIT_TIMEOUT => Some(false),
            _ => None,
        }
    }

    pub fn memory(&self) -> Result<Memory, Reason> {
        const UNSET: usize = usize::MAX;
        let mut c = PROCESS_MEMORY_COUNTERS_EX2 { PrivateWorkingSetSize: UNSET, ..Default::default() };
        c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        // SAFETY: EX2 是 PROCESS_MEMORY_COUNTERS 的擴充，cb 為實際大小。
        let ok = unsafe { GetProcessMemoryInfo(self.h, (&raw mut c).cast(), c.cb) };
        if ok != 0 {
            // 舊系統會略過不認識的欄位，此時哨兵值不變；0 對執行中的行程也不合理。
            let p = c.PrivateWorkingSetSize;
            return Ok(Memory {
                working_set: c.WorkingSetSize as u64,
                private_working_set: (p != UNSET && p != 0).then_some(p as u64),
                private_bytes: c.PrivateUsage as u64,
                page_faults: c.PageFaultCount,
            });
        }
        let mut c =
            PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        // SAFETY: 同上，改用較舊的結構。
        if unsafe { GetProcessMemoryInfo(self.h, (&raw mut c).cast(), c.cb) } == 0 {
            return Err(last_error("GetProcessMemoryInfo"));
        }
        Ok(Memory {
            working_set: c.WorkingSetSize as u64,
            private_working_set: None,
            private_bytes: c.PrivateUsage as u64,
            page_faults: c.PageFaultCount,
        })
    }

    /// 核心加使用者時間，單位 100ns。
    pub fn cpu_100ns(&self) -> Result<u64, Reason> {
        let mut t = [FILETIME::default(); 4];
        let [a, b, c, d] = &mut t;
        // SAFETY: 四個輸出指標皆有效。
        if unsafe { GetProcessTimes(self.h, a, b, c, d) } == 0 {
            return Err(last_error("GetProcessTimes"));
        }
        Ok(super::filetime(&t[2]) + super::filetime(&t[3]))
    }

    /// 累計讀取與寫入位元組。
    pub fn io_bytes(&self) -> Result<(u64, u64), Reason> {
        let mut c = IO_COUNTERS::default();
        // SAFETY: 輸出指標有效。
        if unsafe { GetProcessIoCounters(self.h, &mut c) } == 0 {
            return Err(last_error("GetProcessIoCounters"));
        }
        Ok((c.ReadTransferCount, c.WriteTransferCount))
    }

    pub fn image_path(&self) -> Result<String, Reason> {
        let mut buf = vec![0u16; 32_768];
        let mut n = buf.len() as u32;
        // SAFETY: n 為緩衝區容量，成功時改為實際長度。
        if unsafe { QueryFullProcessImageNameW(self.h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut n) } == 0 {
            return Err(last_error("QueryFullProcessImageNameW"));
        }
        String::from_utf16(&buf[..n as usize]).map_err(|_| Reason::new(Code::ApiError, "路徑不是有效的 UTF-16"))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: h 只在這裡關閉一次。
        unsafe { CloseHandle(self.h) };
    }
}
