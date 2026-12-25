//! Windows 採集層。整個專案只有這個模組含有 unsafe 與系統 API 呼叫。

pub mod disk;
pub mod etw;
pub mod hotkey;
pub mod mapped;
pub mod pdh;
pub mod process;
pub mod system;
#[cfg(test)]
mod tests;

use pdh::{Counter, Pdh, ProcField, ProcessCounters};
use process::Process;
use ql_coldram_core::gpu;
use ql_coldram_core::metrics::M;
use ql_coldram_core::model::{Code, GameInfo, Reading, Readings, Reason};
use ql_coldram_core::quality::HANDLE_OK;
use ql_coldram_core::rate::{latency_ms, process_cpu_pct, Rate, SystemCpu, Unwrap32};
use ql_coldram_core::timefmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Console::*;
use windows_sys::Win32::System::Threading::CreateMutexW;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn from_wide(s: &[u16]) -> String {
    let n = s.iter().position(|c| *c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..n])
}

/// # Safety
/// `p` 必須為空值，或指向以 NUL 結尾的 UTF-16 字串。
unsafe fn from_wide_ptr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    // SAFETY: 由呼叫端保證以 NUL 結尾。
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

fn filetime(t: &FILETIME) -> u64 {
    u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)
}

fn last_error(api: &str) -> Reason {
    // SAFETY: 無參數。
    let e = unsafe { GetLastError() };
    let code = match e {
        ERROR_ACCESS_DENIED => Code::AccessDenied,
        ERROR_CALL_NOT_IMPLEMENTED | ERROR_NOT_SUPPORTED => Code::NotSupported,
        _ => Code::ApiError,
    };
    Reason::new(code, format!("{api} 錯誤碼 {e}"))
}

static STOP: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);

pub fn stop_requested() -> bool {
    STOP.load(Ordering::Acquire)
}

/// 主流程收尾完成，讓關閉主控台的處理常式可以返回。
pub fn mark_done() {
    DONE.store(true, Ordering::Release);
}

unsafe extern "system" fn on_ctrl(kind: u32) -> BOOL {
    STOP.store(true, Ordering::Release);
    if kind == CTRL_CLOSE_EVENT || kind == CTRL_LOGOFF_EVENT || kind == CTRL_SHUTDOWN_EVENT {
        // 返回後系統會立刻終止行程，先等主流程收尾
        for _ in 0..45 {
            if DONE.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    1
}

pub fn install_ctrl_handler() {
    // SAFETY: 處理常式為靜態函式。
    unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) };
}

/// 同一個登入工作階段只允許一個監測程式，避免兩份互相干擾。
pub fn single_instance() -> bool {
    let name = wide("Local\\QL-ColdRAM-FC-Monitor");
    // SAFETY: 名稱以 NUL 結尾。控制代碼刻意保留到行程結束。
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        !(h.is_null() || GetLastError() == ERROR_ALREADY_EXISTS)
    }
}

struct Counters {
    proc: ProcessCounters,
    page_reads: Counter,
    pages_in: Counter,
    pages_out: Counter,
    standby: [Counter; 3],
    modified: Counter,
    gpu_proc_dedicated: Counter,
    gpu_proc_shared: Counter,
    gpu_dedicated: Counter,
    gpu_shared: Counter,
    gpu_util: Counter,
    disk_read: Counter,
    disk_write: Counter,
    disk_reads: Counter,
    disk_writes: Counter,
    disk_read_sec: Counter,
    disk_write_sec: Counter,
}

struct Target {
    pid: u32,
    exe: String,
    process: Result<Process, Reason>,
    disk: Result<u32, Reason>,
    faults: Unwrap32,
    faults_rate: Rate,
    cpu: Rate,
    read: Rate,
    write: Rate,
    fresh: bool,
}

pub struct Collected {
    pub at: Instant,
    pub utc_ms: i64,
    pub cost_us: u64,
    pub readings: Readings,
    pub warnings: Vec<String>,
}

pub struct Collector {
    pdh: Pdh,
    c: Counters,
    cpus: u32,
    sys_cpu: SystemCpu,
    etw: Result<etw::HardFaults, Reason>,
    target: Option<Target>,
    last: Option<Instant>,
}

impl Collector {
    pub fn new(use_etw: bool) -> Collector {
        let pdh = Pdh::open();
        let a = |p: &str| pdh.add(p);
        let c = Counters {
            proc: ProcessCounters::new(&pdh),
            page_reads: a("\\Memory\\Page Reads/sec"),
            pages_in: a("\\Memory\\Pages Input/sec"),
            pages_out: a("\\Memory\\Pages Output/sec"),
            standby: [
                a("\\Memory\\Standby Cache Reserve Bytes"),
                a("\\Memory\\Standby Cache Normal Priority Bytes"),
                a("\\Memory\\Standby Cache Core Bytes"),
            ],
            modified: a("\\Memory\\Modified Page List Bytes"),
            gpu_proc_dedicated: a("\\GPU Process Memory(*)\\Dedicated Usage"),
            gpu_proc_shared: a("\\GPU Process Memory(*)\\Shared Usage"),
            gpu_dedicated: a("\\GPU Adapter Memory(*)\\Dedicated Usage"),
            gpu_shared: a("\\GPU Adapter Memory(*)\\Shared Usage"),
            gpu_util: a("\\GPU Engine(*)\\Utilization Percentage"),
            disk_read: a("\\PhysicalDisk(*)\\Disk Read Bytes/sec"),
            disk_write: a("\\PhysicalDisk(*)\\Disk Write Bytes/sec"),
            disk_reads: a("\\PhysicalDisk(*)\\Disk Reads/sec"),
            disk_writes: a("\\PhysicalDisk(*)\\Disk Writes/sec"),
            disk_read_sec: a("\\PhysicalDisk(*)\\Avg. Disk sec/Read"),
            disk_write_sec: a("\\PhysicalDisk(*)\\Avg. Disk sec/Write"),
        };
        let etw =
            if use_etw { etw::HardFaults::start() } else { Err(Reason::new(Code::NotEnabled, "未加上 --etw")) };
        Collector { pdh, c, cpus: system::logical_cpus(), sys_cpu: SystemCpu::default(), etw, target: None, last: None }
    }

    pub fn etw_status(&self) -> Result<(), &Reason> {
        self.etw.as_ref().map(|_| ())
    }

    pub fn process_object(&self) -> &'static str {
        self.c.proc.object_name()
    }

    /// 開始監測指定行程。`use_handle` 為 false 時完全不開啟該行程。
    pub fn attach(&mut self, title: &str, exe: &str, pid: u32, use_handle: bool, drive: &str) -> GameInfo {
        let process = if use_handle {
            // 開啟成功不代表權限完整，實際查詢一次才算數
            Process::open(pid).and_then(|p| p.memory().map(|_| p))
        } else {
            Err(Reason::new(Code::NotEnabled, "使用 --no-handle，不開啟遊戲行程"))
        };
        let located = if drive.is_empty() {
            process.as_ref().map_err(Clone::clone).and_then(Process::image_path).and_then(|p| disk::locate(&p))
        } else {
            disk::locate(drive)
        };
        let info = GameInfo {
            title: title.into(),
            exe: exe.into(),
            pid,
            disk_number: located.as_ref().ok().map(|d| d.0),
            disk_is_ssd: located.as_ref().ok().and_then(|d| d.1),
            handle_access: match &process {
                Ok(_) => HANDLE_OK.into(),
                Err(e) => format!("none：{e}"),
            },
        };
        self.target = Some(Target {
            pid,
            exe: exe.into(),
            process,
            disk: located.map(|d| d.0),
            faults: Unwrap32::default(),
            faults_rate: Rate::default(),
            cpu: Rate::default(),
            read: Rate::default(),
            write: Rate::default(),
            fresh: true,
        });
        info
    }

    pub fn detach(&mut self) {
        // 立即關閉控制代碼，避免讓已結束的行程物件滯留
        self.target = None;
    }

    /// 目標是否仍在執行。
    pub fn target_alive(&self) -> bool {
        let Some(t) = &self.target else { return false };
        if let Some(exited) = t.process.as_ref().ok().and_then(Process::exited) {
            return !exited;
        }
        // 列舉失敗時不誤判為結束，等下一秒再確認
        // 一併比對名稱，避免行程編號被其他程式重複使用
        process::list().is_none_or(|l| l.iter().any(|e| e.pid == t.pid && e.exe.eq_ignore_ascii_case(&t.exe)))
    }

    pub fn sample(&mut self) -> Collected {
        let at = Instant::now();
        let utc_ms = timefmt::now_utc_ms();
        let dt = self.last.replace(at).map(|p| at.duration_since(p).as_secs_f64());
        let mut warnings = Vec::new();
        let mut r = Readings::all_unavailable(Code::ProcessNotRunning.into());

        // 兩個來源盡量在相近時刻讀取
        let direct = self.target.as_ref().map(|t| {
            let p = t.process.as_ref().map_err(Clone::clone);
            (p.clone().and_then(Process::memory), p.clone().and_then(Process::cpu_100ns), p.and_then(Process::io_bytes))
        });
        self.pdh.collect();
        let pdh = &self.pdh;
        let c = &self.c;

        // 系統
        match system::performance() {
            Ok(p) => {
                r.set(M::SysCommit, Ok(p.commit as f64));
                r.set(M::SysCommitLimit, Ok(p.commit_limit as f64));
                r.set(M::SysAvailable, Ok(p.available as f64));
            }
            Err(e) => {
                for m in [M::SysCommit, M::SysCommitLimit, M::SysAvailable] {
                    r.set(m, Err(e.clone()));
                }
            }
        }
        r.set(M::SysCpu, system::cpu_times().and_then(|(i, k, u)| self.sys_cpu.step(i, k, u)));
        r.set(M::SysPageReads, pdh.value(&c.page_reads));
        r.set(M::SysPagesInput, pdh.value(&c.pages_in));
        r.set(M::SysPagesOutput, pdh.value(&c.pages_out));
        r.set(M::SysCompression, c.proc.memory_compression(pdh));
        r.set(M::SysPagefileUsed, system::pagefiles().map(|v| v.iter().map(|f| f.2 as f64).sum()));
        // 三個清單缺一不可，否則總和會偏低
        r.set(M::SysStandby, c.standby.iter().map(|x| pdh.value(x)).sum());
        r.set(M::SysModified, pdh.value(&c.modified));
        r.set(M::SysGpuDedicated, pdh.array(&c.gpu_dedicated).and_then(|v| gpu::sum_all(&v)));
        r.set(M::SysGpuShared, pdh.array(&c.gpu_shared).and_then(|v| gpu::sum_all(&v)));
        let engines = pdh.array(&c.gpu_util);
        r.set(M::SysGpuUtil, engines.as_ref().map_err(Clone::clone).and_then(|v| gpu::busiest_engine(v, None)));

        // 硬錯誤事件即使沒有目標也要取出，避免累積到下一段
        let pid = self.target.as_ref().map(|t| t.pid);
        let faults = match &mut self.etw {
            Ok(e) => e.drain(pid),
            Err(e) => Err(e.clone()),
        };
        if let Ok(d) = &faults {
            if d.lost > 0 {
                warnings.push(format!("ETW 遺失 {} 筆事件或緩衝區，這段期間的遊戲硬錯誤數偏低", d.lost));
            }
        }

        // 遊戲行程與磁碟
        if let (Some(t), Some((mem, cpu, io))) = (&mut self.target, direct) {
            let pid = t.pid;
            let via = |f| c.proc.for_pid(pdh, f, pid);
            let pdh_ws = via(ProcField::WorkingSet);
            let pdh_pb = via(ProcField::PrivateBytes);
            let dt = if std::mem::take(&mut t.fresh) { None } else { dt };
            match mem {
                Ok(m) => {
                    r.set(M::ChkPdhWs, pdh_ws);
                    r.set(M::ChkPdhPrivateBytes, pdh_pb);
                    r.set(M::ProcWs, Ok(m.working_set as f64));
                    r.set(M::ProcPrivateBytes, Ok(m.private_bytes as f64));
                    r.set(
                        M::ProcPrivateWs,
                        match m.private_working_set {
                            Some(v) => Ok(v as f64),
                            None => via(ProcField::PrivateWorkingSet),
                        },
                    );
                    r.set(M::ProcPageFaults, t.faults_rate.step(t.faults.step(m.page_faults), dt));
                }
                Err(e) => {
                    // 備援也失敗時，把兩邊的原因都留下
                    let or = |x: Reading| x.map_err(|p| Reason::new(e.code, format!("{}；備援：{p}", e.detail)));
                    r.set(M::ProcWs, or(pdh_ws));
                    r.set(M::ProcPrivateBytes, or(pdh_pb));
                    r.set(M::ProcPrivateWs, or(via(ProcField::PrivateWorkingSet)));
                    r.set(M::ProcPageFaults, or(via(ProcField::PageFaults)));
                    // 主要數值已經來自 PDH，再拿 PDH 對照只會得到假的一致
                    let same = Reason::new(Code::NotSupported, "主要數值已改用同一來源，無法對照");
                    r.set(M::ChkPdhWs, Err(same.clone()));
                    r.set(M::ChkPdhPrivateBytes, Err(same));
                }
            }
            r.set(M::ProcCpu, process_cpu_pct(cpu.and_then(|v| t.cpu.step(v, dt)), self.cpus));
            r.set(M::ProcRead, io.as_ref().map_err(Clone::clone).and_then(|v| t.read.step(v.0, dt)));
            r.set(M::ProcWrite, io.and_then(|v| t.write.step(v.1, dt)));
            r.set(
                M::ProcHardFaults,
                faults.and_then(|d| match dt {
                    Some(s) if s > 0.0 => Ok(d.process as f64 / s),
                    _ => Err(Code::WarmingUp.into()),
                }),
            );
            r.set(M::ProcGpuDedicated, pdh.array(&c.gpu_proc_dedicated).and_then(|v| gpu::sum_for_pid(&v, pid)));
            r.set(M::ProcGpuShared, pdh.array(&c.gpu_proc_shared).and_then(|v| gpu::sum_for_pid(&v, pid)));
            r.set(M::ProcGpuUtil, engines.and_then(|v| gpu::busiest_engine(&v, Some(pid))));

            let d = |x: &Counter| disk::pick(pdh.array(x), &t.disk);
            r.set(M::DiskRead, d(&c.disk_read));
            r.set(M::DiskWrite, d(&c.disk_write));
            r.set(M::DiskReadLatency, latency_ms(d(&c.disk_read_sec), &d(&c.disk_reads)));
            r.set(M::DiskWriteLatency, latency_ms(d(&c.disk_write_sec), &d(&c.disk_writes)));
        }
        Collected { at, utc_ms, cost_us: at.elapsed().as_micros() as u64, readings: r, warnings }
    }

    /// 到目前為止收到的硬錯誤事件總數（全系統）。
    pub fn etw_total(&self) -> Option<u64> {
        self.etw.as_ref().ok().map(|e| e.total_events)
    }
}
