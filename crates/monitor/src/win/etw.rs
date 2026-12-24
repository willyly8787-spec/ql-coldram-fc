//! 以 ETW 計算硬錯誤次數（需要系統管理員，且使用者明確加上 --etw）。
//!
//! 使用微軟文件記載的 SystemTraceProvider 私有工作階段，只啟用硬錯誤事件。
//! 只累計「哪個執行緒發生幾次」，不保存位址、檔名或任何內容。

use super::wide;
use ql_coldram_core::model::{Code, Reason};
use std::collections::HashMap;
use std::mem::{offset_of, size_of};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Diagnostics::Etw::*;

const SESSION: &str = "QL-ColdRAM-HardFault";
const SESSION_GUID: GUID = GUID::from_u128(0x5b0f6c1e_7f0a_4a53_9a55_2c1d3e8f4a10);
/// 文件中的 PageFault_V2 事件類別
const PAGE_FAULT_GUID: GUID = GUID::from_u128(0x3d6fa8d3_fe05_11d0_9dda_00c04fd7ba7c);
const OPCODE_HARD_FAULT: u8 = 32;
/// x64 的 PageFault_HardFault：InitialTime 8、ReadOffset 8、VirtualAddress 8、FileObject 8、TThreadId 4、ByteCount 4
const THREAD_ID_OFFSET: usize = 32;
const EVENT_LEN: usize = 40;

#[derive(Default)]
struct Counts {
    /// (行程編號, 執行緒編號) → 次數；行程編號為 u32::MAX 代表事件沒有可信的行程編號
    by_thread: HashMap<(u32, u32), u64>,
    total: u64,
}

struct Shared {
    counts: Mutex<Counts>,
    ended: AtomicBool,
}

pub struct HardFaults {
    session: CONTROLTRACE_HANDLE,
    consumer: PROCESSTRACE_HANDLE,
    thread: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
    lost: u32,
    pub total_events: u64,
}

pub struct Drained {
    pub process: u64,
    /// 本次新增的遺失事件數
    pub lost: u32,
}

#[repr(C)]
struct Props {
    p: EVENT_TRACE_PROPERTIES,
    name: [u16; 64],
}

fn props() -> Box<Props> {
    let mut b = Box::new(Props { p: EVENT_TRACE_PROPERTIES::default(), name: [0; 64] });
    b.p.Wnode.BufferSize = size_of::<Props>() as u32;
    b.p.Wnode.Guid = SESSION_GUID;
    b.p.Wnode.ClientContext = 1;
    b.p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
    b.p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE | EVENT_TRACE_SYSTEM_LOGGER_MODE;
    b.p.EnableFlags = EVENT_TRACE_FLAG_MEMORY_HARD_FAULTS;
    b.p.FlushTimer = 1;
    b.p.LoggerNameOffset = offset_of!(Props, name) as u32;
    b
}

fn err(api: &str, code: u32) -> Reason {
    let c = if code == ERROR_ACCESS_DENIED { Code::AccessDenied } else { Code::ApiError };
    Reason::new(c, format!("{api} 錯誤碼 {code}"))
}

fn same(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

unsafe extern "system" fn on_event(rec: *mut EVENT_RECORD) {
    // SAFETY: ETW 保證 rec 在回呼期間有效；UserContext 是 start 傳入的 Shared，存活到執行緒結束之後。
    unsafe {
        let r = &*rec;
        if r.EventHeader.EventDescriptor.Opcode != OPCODE_HARD_FAULT
            || !same(&r.EventHeader.ProviderId, &PAGE_FAULT_GUID)
            || (r.UserDataLength as usize) < EVENT_LEN
        {
            return;
        }
        let tid = r.UserData.cast::<u8>().add(THREAD_ID_OFFSET).cast::<u32>().read_unaligned();
        // 標頭的執行緒與事件內容一致時，標頭的行程編號才可信；否則改由執行緒清單對應
        let pid = if r.EventHeader.ThreadId == tid { r.EventHeader.ProcessId } else { u32::MAX };
        let s = &*r.UserContext.cast::<Shared>();
        if let Ok(mut c) = s.counts.lock() {
            *c.by_thread.entry((pid, tid)).or_default() += 1;
            c.total += 1;
        }
    }
}

impl HardFaults {
    pub fn start() -> Result<HardFaults, Reason> {
        let name = wide(SESSION);
        let mut h = CONTROLTRACE_HANDLE::default();
        let mut p = props();
        // SAFETY: Props 為連續記憶體，BufferSize 與名稱位移皆正確。
        let mut st = unsafe { StartTraceW(&mut h, name.as_ptr(), &mut p.p) };
        if st == ERROR_ALREADY_EXISTS {
            // 只可能是本工具上次異常中斷留下的同名工作階段
            let mut old = props();
            // SAFETY: 以名稱停止自己的工作階段。
            unsafe {
                ControlTraceW(CONTROLTRACE_HANDLE::default(), name.as_ptr(), &mut old.p, EVENT_TRACE_CONTROL_STOP)
            };
            p = props();
            // SAFETY: 同上。
            st = unsafe { StartTraceW(&mut h, name.as_ptr(), &mut p.p) };
        }
        if st != 0 {
            return Err(err("StartTraceW", st));
        }

        let shared = Arc::new(Shared { counts: Mutex::default(), ended: AtomicBool::new(false) });
        let mut lname = name.clone();
        let mut lf = EVENT_TRACE_LOGFILEW { LoggerName: lname.as_mut_ptr(), ..Default::default() };
        lf.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        lf.Anonymous2.EventRecordCallback = Some(on_event);
        lf.Context = Arc::as_ptr(&shared) as *mut _;
        // SAFETY: lf 與名稱在呼叫期間有效；Context 指向的 Shared 由 HardFaults 與執行緒共同持有。
        let consumer = unsafe { OpenTraceW(&mut lf) };
        if consumer.Value == u64::MAX {
            // SAFETY: 無參數。
            let e = unsafe { GetLastError() };
            stop(h);
            return Err(err("OpenTraceW", e));
        }
        let s = Arc::clone(&shared);
        let value = consumer.Value;
        let thread = std::thread::spawn(move || {
            let c = PROCESSTRACE_HANDLE { Value: value };
            // SAFETY: 控制代碼有效；此呼叫會阻塞到工作階段停止。
            unsafe { ProcessTrace(&c, 1, std::ptr::null(), std::ptr::null()) };
            s.ended.store(true, Ordering::Release);
        });
        Ok(HardFaults { session: h, consumer, thread: Some(thread), shared, lost: 0, total_events: 0 })
    }

    /// 取出上次呼叫以來的次數。工作階段若已中止則回報錯誤，不回報 0。
    pub fn drain(&mut self, pid: Option<u32>) -> Result<Drained, Reason> {
        if self.shared.ended.load(Ordering::Acquire) {
            return Err(Reason::new(Code::ApiError, "ETW 工作階段已中止"));
        }
        let mut p = props();
        // SAFETY: 只查詢自己的工作階段狀態。
        let st = unsafe { ControlTraceW(self.session, std::ptr::null(), &mut p.p, EVENT_TRACE_CONTROL_QUERY) };
        if st != 0 {
            return Err(err("ControlTraceW", st));
        }
        let lost_total = p.p.EventsLost.wrapping_add(p.p.RealTimeBuffersLost);
        let lost = lost_total.wrapping_sub(std::mem::replace(&mut self.lost, lost_total));
        let c = match self.shared.counts.lock() {
            Ok(mut g) => std::mem::take(&mut *g),
            Err(_) => return Err(Reason::new(Code::ApiError, "ETW 計數鎖毀損")),
        };
        self.total_events += c.total;
        let mut process = 0;
        if let Some(pid) = pid {
            let mut tids: Option<Vec<u32>> = None;
            for ((p, t), n) in &c.by_thread {
                let mine = if *p == u32::MAX {
                    tids.get_or_insert_with(|| super::process::threads_of(pid)).contains(t)
                } else {
                    *p == pid
                };
                if mine {
                    process += n;
                }
            }
        }
        Ok(Drained { process, lost })
    }
}

fn stop(h: CONTROLTRACE_HANDLE) {
    let mut p = props();
    // SAFETY: 停止自己建立的工作階段。
    unsafe { ControlTraceW(h, std::ptr::null(), &mut p.p, EVENT_TRACE_CONTROL_STOP) };
}

impl Drop for HardFaults {
    fn drop(&mut self) {
        stop(self.session);
        // SAFETY: consumer 只關閉一次；ERROR_CTX_CLOSE_PENDING 屬正常。
        unsafe { CloseTrace(self.consumer) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(s: &Arc<Shared>, provider: GUID, opcode: u8, header: (u32, u32), tid: u32, len: usize) {
        let mut data = [0u8; EVENT_LEN];
        data[THREAD_ID_OFFSET..THREAD_ID_OFFSET + 4].copy_from_slice(&tid.to_le_bytes());
        let mut r = EVENT_RECORD::default();
        r.EventHeader.ProviderId = provider;
        r.EventHeader.EventDescriptor.Opcode = opcode;
        (r.EventHeader.ProcessId, r.EventHeader.ThreadId) = header;
        r.UserData = data.as_mut_ptr().cast();
        r.UserDataLength = len as u16;
        r.UserContext = Arc::as_ptr(s) as *mut _;
        // SAFETY: r 與 data 在呼叫期間有效。
        unsafe { on_event(&mut r) };
    }

    #[test]
    fn counts_only_well_formed_hard_faults() {
        let s = Arc::new(Shared { counts: Mutex::default(), ended: AtomicBool::new(false) });
        feed(&s, PAGE_FAULT_GUID, OPCODE_HARD_FAULT, (100, 7), 7, EVENT_LEN);
        feed(&s, PAGE_FAULT_GUID, OPCODE_HARD_FAULT, (100, 7), 7, EVENT_LEN);
        // 標頭執行緒與內容不符：不採信標頭的行程編號
        feed(&s, PAGE_FAULT_GUID, OPCODE_HARD_FAULT, (100, 9), 8, EVENT_LEN);
        // 其他提供者、其他事件、長度不足都要略過
        feed(&s, SESSION_GUID, OPCODE_HARD_FAULT, (100, 7), 7, EVENT_LEN);
        feed(&s, PAGE_FAULT_GUID, 10, (100, 7), 7, EVENT_LEN);
        feed(&s, PAGE_FAULT_GUID, OPCODE_HARD_FAULT, (100, 7), 7, EVENT_LEN - 1);
        let c = s.counts.lock().unwrap();
        assert_eq!(c.total, 3);
        assert_eq!(c.by_thread[&(100, 7)], 2);
        assert_eq!(c.by_thread[&(u32::MAX, 8)], 1);
    }
}
