//! PDH 效能計數器。一律使用 PdhAddEnglishCounterW，繁體中文 Windows 也能用英文路徑。

use super::{from_wide_ptr, wide};
use ql_coldram_core::model::{Code, Reading, Reason};
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::Performance::*;

/// pdh.h 定義的旗標，windows-sys 沒有匯出。多核心行程的百分比可超過 100，不可截斷。
const PDH_FMT_NOCAP100: PDH_FMT = 0x0000_8000;

/// 註冊失敗的計數器保留原因，之後每次讀取都回報同一原因。
pub struct Counter(Result<PDH_HCOUNTER, Reason>);

impl Counter {
    pub fn missing(&self) -> bool {
        self.0.is_err()
    }
}

pub struct Pdh {
    query: Result<PDH_HQUERY, Reason>,
    /// 成功收集的次數；速率型計數器至少需要兩次
    collected: u32,
    last_error: Option<Reason>,
}

fn reason(status: u32, collected: u32) -> Reason {
    let hex = format!("PDH 0x{status:08X}");
    match status {
        PDH_CSTATUS_NO_OBJECT | PDH_CSTATUS_NO_COUNTER | PDH_CSTATUS_NO_COUNTERNAME => {
            Reason::new(Code::CounterMissing, hex)
        }
        PDH_CSTATUS_NO_INSTANCE | PDH_NO_DATA => Reason::new(Code::InstanceNotFound, hex),
        PDH_ACCESS_DENIED => Reason::new(Code::AccessDenied, hex),
        PDH_INVALID_DATA | PDH_CSTATUS_INVALID_DATA if collected < 2 => Code::WarmingUp.into(),
        _ => Reason::new(Code::ApiError, hex),
    }
}

fn valid(cstatus: u32) -> bool {
    cstatus == PDH_CSTATUS_VALID_DATA || cstatus == PDH_CSTATUS_NEW_DATA
}

impl Pdh {
    pub fn open() -> Pdh {
        let mut q: PDH_HQUERY = null_mut();
        // SAFETY: 輸出指標有效；沒有指定資料來源，代表即時資料。
        let st = unsafe { PdhOpenQueryW(null(), 0, &mut q) };
        Pdh { query: if st == 0 { Ok(q) } else { Err(reason(st, 0)) }, collected: 0, last_error: None }
    }

    pub fn add(&self, path: &str) -> Counter {
        let q = match &self.query {
            Ok(q) => *q,
            Err(e) => return Counter(Err(e.clone())),
        };
        let mut c: PDH_HCOUNTER = null_mut();
        let w = wide(path);
        // SAFETY: q 由 PdhOpenQueryW 取得且仍開啟；字串以 NUL 結尾。
        let st = unsafe { PdhAddEnglishCounterW(q, w.as_ptr(), 0, &mut c) };
        Counter(if st == 0 { Ok(c) } else { Err(reason(st, 2)) })
    }

    pub fn collect(&mut self) {
        let Ok(q) = self.query else { return };
        // SAFETY: q 有效。
        let st = unsafe { PdhCollectQueryData(q) };
        if st == 0 {
            self.collected += 1;
            self.last_error = None;
        } else {
            self.last_error = Some(reason(st, 2));
        }
    }

    fn ready(&self, c: &Counter) -> Result<PDH_HCOUNTER, Reason> {
        let h = c.0.clone()?;
        match &self.last_error {
            Some(e) => Err(e.clone()),
            None => Ok(h),
        }
    }

    /// 讀取單一實例計數器。
    pub fn value(&self, c: &Counter) -> Reading {
        let h = self.ready(c)?;
        let mut v = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: h 有效，v 為輸出緩衝區。
        let st = unsafe { PdhGetFormattedCounterValue(h, PDH_FMT_DOUBLE | PDH_FMT_NOCAP100, null_mut(), &mut v) };
        if st != 0 {
            return Err(reason(st, self.collected));
        }
        if !valid(v.CStatus) {
            return Err(reason(v.CStatus, self.collected));
        }
        // SAFETY: 要求 PDH_FMT_DOUBLE，聯集內為 doubleValue。
        Ok(unsafe { v.Anonymous.doubleValue })
    }

    /// 讀取萬用字元計數器的所有有效實例。
    pub fn array(&self, c: &Counter) -> Result<Vec<(String, f64)>, Reason> {
        let h = self.ready(c)?;
        let fmt = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: 第一次呼叫只查詢所需大小。
        let st = unsafe { PdhGetFormattedCounterArrayW(h, fmt, &mut size, &mut count, null_mut()) };
        if st != PDH_MORE_DATA {
            return if st == 0 { Ok(Vec::new()) } else { Err(reason(st, self.collected)) };
        }
        // 以 u64 配置，確保 8 位元組對齊
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: buf 至少有 size 位元組且對齊足夠。
        let st = unsafe { PdhGetFormattedCounterArrayW(h, fmt, &mut size, &mut count, items) };
        if st != 0 {
            return Err(reason(st, self.collected));
        }
        let mut out = Vec::with_capacity(count as usize);
        let mut skipped = None;
        for i in 0..count as usize {
            // SAFETY: PDH 保證前 count 項已初始化，名稱指標指向同一個 buf。
            let (name, st, v) = unsafe {
                let it = &*items.add(i);
                (from_wide_ptr(it.szName), it.FmtValue.CStatus, it.FmtValue.Anonymous.doubleValue)
            };
            if valid(st) {
                out.push((name, v));
            } else {
                skipped = Some(st);
            }
        }
        match (out.is_empty(), skipped) {
            (true, Some(st)) => Err(reason(st, self.collected)),
            _ => Ok(out),
        }
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        if let Ok(q) = self.query {
            // SAFETY: q 只在這裡關閉一次。
            unsafe { PdhCloseQuery(q) };
        }
    }
}

/// 行程計數器。Windows 11 優先使用實例名稱帶 PID 的 Process V2，
/// 沒有時改用傳統 Process 物件並以 ID Process 對應。
pub struct ProcessCounters {
    v2: bool,
    id: Counter,
    ws: Counter,
    ws_private: Counter,
    private_bytes: Counter,
    faults: Counter,
}

#[derive(Clone, Copy)]
pub enum ProcField {
    WorkingSet,
    PrivateWorkingSet,
    PrivateBytes,
    PageFaults,
}

impl ProcessCounters {
    pub fn new(p: &Pdh) -> ProcessCounters {
        let build = |obj: &str, v2: bool| ProcessCounters {
            v2,
            id: p.add(&format!("\\{obj}(*)\\{}", if v2 { "Process ID" } else { "ID Process" })),
            ws: p.add(&format!("\\{obj}(*)\\Working Set")),
            ws_private: p.add(&format!("\\{obj}(*)\\Working Set - Private")),
            private_bytes: p.add(&format!("\\{obj}(*)\\Private Bytes")),
            faults: p.add(&format!("\\{obj}(*)\\Page Faults/sec")),
        };
        let v2 = build("Process V2", true);
        if v2.ws.missing() {
            build("Process", false)
        } else {
            v2
        }
    }

    pub fn object_name(&self) -> &'static str {
        if self.v2 {
            "Process V2"
        } else {
            "Process"
        }
    }

    fn counter(&self, f: ProcField) -> &Counter {
        match f {
            ProcField::WorkingSet => &self.ws,
            ProcField::PrivateWorkingSet => &self.ws_private,
            ProcField::PrivateBytes => &self.private_bytes,
            ProcField::PageFaults => &self.faults,
        }
    }

    pub fn for_pid(&self, p: &Pdh, f: ProcField, pid: u32) -> Reading {
        let items = p.array(self.counter(f))?;
        let hit = if self.v2 {
            let suffix = format!(":{pid}");
            items.iter().find(|(n, _)| n.ends_with(&suffix)).map(|i| i.1)
        } else {
            // 傳統物件會有同名行程。只有兩個陣列逐項同名時才用位置對應，否則寧可回報取不到。
            let ids = p.array(&self.id)?;
            if ids.len() != items.len() || ids.iter().zip(&items).any(|(a, b)| a.0 != b.0) {
                return Err(Reason::new(Code::ApiError, "行程實例清單不一致"));
            }
            ids.iter().position(|(_, id)| *id == f64::from(pid)).map(|i| items[i].1)
        };
        hit.ok_or_else(|| Reason::new(Code::InstanceNotFound, format!("{} 沒有 PID {pid}", self.object_name())))
    }

    /// 壓縮存放區行程的 Working Set，用來推估壓縮後占用。
    pub fn memory_compression(&self, p: &Pdh) -> Reading {
        p.array(&self.ws)?
            .iter()
            .find(|(n, _)| n.split(':').next() == Some("Memory Compression"))
            .map(|i| i.1)
            .ok_or_else(|| Reason::new(Code::InstanceNotFound, "沒有 Memory Compression 行程，可能未啟用記憶體壓縮"))
    }
}
