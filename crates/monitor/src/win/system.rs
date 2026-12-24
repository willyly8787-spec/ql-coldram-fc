//! 系統層級的唯讀查詢，以及環境資訊。

use super::{filetime, from_wide, from_wide_ptr, last_error};
use ql_coldram_core::model::{Host, Reason};
use std::mem::size_of;
use std::ptr::{null, null_mut};
use windows_sys::core::BOOL;
use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::ProcessStatus::*;
use windows_sys::Win32::System::SystemInformation::{GetNativeSystemInfo, OSVERSIONINFOEXW, SYSTEM_INFO};
use windows_sys::Win32::System::SystemServices::VER_NT_WORKSTATION;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::Time::*;

pub struct Perf {
    pub commit: u64,
    pub commit_limit: u64,
    pub available: u64,
    pub total: u64,
}

pub fn performance() -> Result<Perf, Reason> {
    let mut p = PERFORMANCE_INFORMATION { cb: size_of::<PERFORMANCE_INFORMATION>() as u32, ..Default::default() };
    // SAFETY: cb 為結構實際大小。
    if unsafe { GetPerformanceInfo(&mut p, p.cb) } == 0 {
        return Err(last_error("GetPerformanceInfo"));
    }
    let k = p.PageSize as u64;
    Ok(Perf {
        commit: p.CommitTotal as u64 * k,
        commit_limit: p.CommitLimit as u64 * k,
        available: p.PhysicalAvailable as u64 * k,
        total: p.PhysicalTotal as u64 * k,
    })
}

/// (idle, kernel, user)，單位 100ns；kernel 已包含 idle。
pub fn cpu_times() -> Result<(u64, u64, u64), Reason> {
    let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: 三個輸出指標皆有效。
    if unsafe { GetSystemTimes(&mut i, &mut k, &mut u) } == 0 {
        return Err(last_error("GetSystemTimes"));
    }
    Ok((filetime(&i), filetime(&k), filetime(&u)))
}

pub fn logical_cpus() -> u32 {
    // SAFETY: 無指標參數。
    unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }
}

fn page_size() -> u64 {
    let mut s = SYSTEM_INFO::default();
    // SAFETY: 輸出指標有效。
    unsafe { GetNativeSystemInfo(&mut s) };
    u64::from(s.dwPageSize)
}

unsafe extern "system" fn on_pagefile(
    ctx: *mut core::ffi::c_void,
    info: *mut ENUM_PAGE_FILE_INFORMATION,
    name: windows_sys::core::PCWSTR,
) -> BOOL {
    // SAFETY: ctx 是下方 pagefiles 傳入的 Vec，回呼在該函式返回前同步執行完畢。
    unsafe {
        let v = &mut *ctx.cast::<Vec<(String, u64, u64)>>();
        v.push((from_wide_ptr(name), (*info).TotalSize as u64, (*info).TotalInUse as u64));
    }
    1
}

/// (路徑, 大小, 使用中)，單位為位元組。
pub fn pagefiles() -> Result<Vec<(String, u64, u64)>, Reason> {
    let mut v: Vec<(String, u64, u64)> = Vec::new();
    // SAFETY: 回呼簽章相符，ctx 在呼叫期間有效。
    if unsafe { EnumPageFilesW(Some(on_pagefile), (&raw mut v).cast()) } == 0 {
        return Err(last_error("EnumPageFilesW"));
    }
    let k = page_size();
    for f in &mut v {
        f.1 *= k;
        f.2 *= k;
    }
    Ok(v)
}

/// 回傳主版本、次版本、組建編號，以及是否為 Windows Server。
fn os_version() -> (u32, u32, u32, bool) {
    let mut v = OSVERSIONINFOEXW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOEXW>() as u32, ..Default::default() };
    // SAFETY: 此函式接受 OSVERSIONINFOW 或 OSVERSIONINFOEXW，以已設定的結構大小區分；必定成功。
    unsafe { RtlGetVersion((&raw mut v).cast()) };
    (v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber, u32::from(v.wProductType) != VER_NT_WORKSTATION)
}

/// Wine 會在 ntdll 匯出 wine_get_version，真正的 Windows 沒有。
pub fn compat_layer() -> Option<String> {
    let name = super::wide("ntdll.dll");
    // SAFETY: ntdll 必定已載入；函式簽章為 Wine 公開文件所定義，回傳靜態字串。
    unsafe {
        let m = GetModuleHandleW(name.as_ptr());
        if m.is_null() {
            return None;
        }
        let f = GetProcAddress(m, c"wine_get_version".as_ptr().cast())?;
        let f: extern "C" fn() -> *const core::ffi::c_char = std::mem::transmute(f);
        let p = f();
        let v = if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() };
        Some(format!("Wine {v}").trim().to_string())
    }
}

fn cpu_brand() -> Option<String> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        if __cpuid(0x8000_0000).eax < 0x8000_0004 {
            return None;
        }
        let mut b = Vec::with_capacity(48);
        for leaf in 0x8000_0002u32..=0x8000_0004 {
            let r = __cpuid(leaf);
            for x in [r.eax, r.ebx, r.ecx, r.edx] {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
        let s = String::from_utf8_lossy(&b);
        let s = s.trim_end_matches('\0').split_whitespace().collect::<Vec<_>>().join(" ");
        (!s.is_empty()).then_some(s)
    }
    #[cfg(not(target_arch = "x86_64"))]
    None
}

fn gpus() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for i in 0..32 {
        let mut d = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // SAFETY: cb 已設定。
        if unsafe { EnumDisplayDevicesW(null(), i, &mut d, 0) } == 0 {
            break;
        }
        let n = from_wide(&d.DeviceString);
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

pub fn elevated() -> Option<bool> {
    let mut t: HANDLE = null_mut();
    // SAFETY: 只查詢自己行程的權杖。
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t) == 0 {
            return None;
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut n = 0;
        let ok =
            GetTokenInformation(t, TokenElevation, (&raw mut e).cast(), size_of::<TOKEN_ELEVATION>() as u32, &mut n);
        CloseHandle(t);
        (ok != 0).then_some(e.TokenIsElevated != 0)
    }
}

/// 目前與 UTC 的差距，單位為分鐘，東邊為正。
pub fn utc_offset_min() -> i32 {
    let mut z = TIME_ZONE_INFORMATION::default();
    // SAFETY: 輸出指標有效。
    match unsafe { GetTimeZoneInformation(&mut z) } {
        2 => -(z.Bias + z.DaylightBias),
        1 => -(z.Bias + z.StandardBias),
        _ => -z.Bias,
    }
}

pub fn os_name(major: u32, minor: u32, build: u32, server: bool) -> String {
    match (major, server) {
        (_, true) => "Windows Server".into(),
        (10, false) if build >= 22000 => "Windows 11".into(),
        _ => format!("Windows {major}.{minor}"),
    }
}

pub fn host() -> Host {
    let (major, minor, build, server) = os_version();
    let compat = compat_layer();
    let name = os_name(major, minor, build, server);
    Host {
        os: match &compat {
            Some(l) => format!("{l}（模擬 {name}，組建 {build}）"),
            None => format!("{name}，組建 {build}"),
        },
        os_build: Some(build),
        os_server: Some(server),
        compat_layer: compat,
        cpu: cpu_brand(),
        logical_cpus: Some(logical_cpus()).filter(|n| *n > 0),
        total_physical_bytes: performance().ok().map(|p| p.total),
        gpus: gpus(),
        pagefiles: pagefiles()
            .unwrap_or_default()
            .into_iter()
            .map(|(p, total, _)| {
                format!("{}（{}）", p.trim_start_matches("\\??\\"), ql_coldram_core::html::bytes(total as f64))
            })
            .collect(),
        elevated: elevated(),
    }
}
