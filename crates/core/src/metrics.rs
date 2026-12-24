//! 指標定義表。CSV 欄位、JSON 鍵、報告與 `metrics` 指令都由這張表產生。

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Bytes,
    BytesPerSec,
    PerSec,
    Percent,
    Millis,
}

impl Unit {
    pub fn is_rate(self) -> bool {
        matches!(self, Unit::BytesPerSec | Unit::PerSec)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// 遊戲行程
    Process,
    /// 整個系統
    System,
    /// 遊戲所在的實體磁碟
    Disk,
    /// 只用來交叉驗證的第二來源
    Check,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::Process => "遊戲行程",
            Scope::System => "整個系統",
            Scope::Disk => "遊戲所在磁碟",
            Scope::Check => "交叉驗證",
        }
    }
}

/// 證據等級：直接量測，或只能間接推測。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Direct,
    Indirect,
}

impl Evidence {
    pub fn label(self) -> &'static str {
        match self {
            Evidence::Direct => "直接量測",
            Evidence::Indirect => "間接推測",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct MetricDef {
    pub id: &'static str,
    pub name: &'static str,
    pub unit: Unit,
    pub scope: Scope,
    pub evidence: Evidence,
    pub source: &'static str,
    pub note: &'static str,
}

macro_rules! metrics {
    ($( $var:ident = $id:literal, $name:literal, $unit:ident, $scope:ident, $ev:ident, $src:literal, $note:literal; )*) => {
        /// 指標索引；順序就是 CSV 欄位順序。
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(usize)]
        pub enum M { $( $var ),* }

        pub static METRICS: &[MetricDef] = &[ $( MetricDef {
            id: $id, name: $name, unit: Unit::$unit, scope: Scope::$scope,
            evidence: Evidence::$ev, source: $src, note: $note,
        } ),* ];

        pub static ALL: &[M] = &[ $( M::$var ),* ];
    };
}

metrics! {
    ProcWs = "proc_working_set_bytes", "Working Set", Bytes, Process, Direct,
        "GetProcessMemoryInfo.WorkingSetSize；備援 PDH Process\\Working Set",
        "目前駐留在實體記憶體的頁面，含共享頁。數值高不代表這些頁面正在使用。";
    ProcPrivateWs = "proc_private_working_set_bytes", "Private Working Set", Bytes, Process, Direct,
        "PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize；備援 PDH Process\\Working Set - Private",
        "Working Set 之中不與其他行程共享的部分。EX2 需要 Windows 11 22H2 加 2023 年 9 月累積更新以上。";
    ProcPrivateBytes = "proc_private_bytes", "Private Bytes", Bytes, Process, Direct,
        "PROCESS_MEMORY_COUNTERS_EX.PrivateUsage；備援 PDH Process\\Private Bytes",
        "行程的私有認可量（commit charge），不等於實體記憶體用量。";
    ProcPageFaults = "proc_page_faults_per_s", "Page Faults", PerSec, Process, Direct,
        "GetProcessMemoryInfo.PageFaultCount 差分；備援 PDH Process\\Page Faults/sec",
        "軟錯誤與硬錯誤合計，單看此值無法區分兩者。";
    ProcHardFaults = "proc_hard_faults_per_s", "Hard Faults（遊戲）", PerSec, Process, Direct,
        "ETW PageFault_HardFault 事件（SystemTraceProvider）",
        "需要以系統管理員執行並加上 --etw，否則為 unavailable。";
    ProcCpu = "proc_cpu_pct", "CPU（遊戲）", Percent, Process, Direct,
        "GetProcessTimes 差分 ÷（時間 × 邏輯處理器數）",
        "以全部邏輯處理器為 100%。工作管理員採用含頻率加權的 Utility，數值會不同。";
    ProcRead = "proc_io_read_bytes_per_s", "I/O 讀取（遊戲）", BytesPerSec, Process, Direct,
        "GetProcessIoCounters.ReadTransferCount 差分",
        "涵蓋該行程所有 I/O（檔案、網路、裝置），不等於 SSD 實際流量；命中快取的讀取也會計入。";
    ProcWrite = "proc_io_write_bytes_per_s", "I/O 寫入（遊戲）", BytesPerSec, Process, Direct,
        "GetProcessIoCounters.WriteTransferCount 差分",
        "同上，涵蓋所有 I/O。";
    ProcGpuDedicated = "proc_gpu_dedicated_bytes", "專用 GPU 記憶體（遊戲）", Bytes, Process, Direct,
        "PDH GPU Process Memory\\Dedicated Usage",
        "微軟 KB 4490156 記載此計數器在 Windows 10 1709 以後可能誤報持續成長，須與整體值對照。";
    ProcGpuShared = "proc_gpu_shared_bytes", "共享 GPU 記憶體（遊戲）", Bytes, Process, Direct,
        "PDH GPU Process Memory\\Shared Usage",
        "使用系統記憶體的 GPU 配置；同樣受 KB 4490156 影響。";
    ProcGpuUtil = "proc_gpu_util_pct", "GPU（遊戲）", Percent, Process, Direct,
        "PDH GPU Engine\\Utilization Percentage，取遊戲最忙的引擎",
        "各引擎不相加，取最大值，與工作管理員的彙總方式相同。";
    SysCommit = "sys_commit_bytes", "System Commit", Bytes, System, Direct,
        "GetPerformanceInfo.CommitTotal × PageSize", "整個系統已認可的記憶體。";
    SysCommitLimit = "sys_commit_limit_bytes", "Commit Limit", Bytes, System, Direct,
        "GetPerformanceInfo.CommitLimit × PageSize", "實體記憶體加上目前分頁檔大小；分頁檔擴充時會變動。";
    SysAvailable = "sys_available_physical_bytes", "Available Physical Memory", Bytes, System, Direct,
        "GetPerformanceInfo.PhysicalAvailable × PageSize", "standby、free、zero 三個清單的總和。";
    SysPageReads = "sys_hard_fault_reads_per_s", "硬錯誤讀取次數（系統）", PerSec, System, Direct,
        "PDH Memory\\Page Reads/sec", "為解決硬錯誤而讀磁碟的次數，屬全系統，不能直接歸因於遊戲。";
    SysPagesInput = "sys_pages_input_per_s", "分頁讀入（系統）", PerSec, System, Direct,
        "PDH Memory\\Pages Input/sec", "為解決硬錯誤讀入的頁數，一次讀取可帶入多頁。";
    SysPagesOutput = "sys_pages_output_per_s", "分頁寫出（系統）", PerSec, System, Direct,
        "PDH Memory\\Pages Output/sec", "為釋放實體記憶體而寫到磁碟的頁數。";
    SysCompression = "sys_memory_compression_ws_bytes", "Memory Compression 駐留量", Bytes, System, Indirect,
        "PDH Process(Memory Compression)\\Working Set",
        "以壓縮存放區行程的 Working Set 推估壓縮後占用。沒有公開 API 能取得壓縮前大小或各行程占比。";
    SysPagefileUsed = "sys_pagefile_used_bytes", "分頁檔使用量", Bytes, System, Direct,
        "EnumPageFilesW.TotalInUse × PageSize", "所有分頁檔合計，屬全系統。";
    SysStandby = "sys_standby_bytes", "Standby 清單", Bytes, System, Direct,
        "PDH Memory\\Standby Cache（Reserve + Normal Priority + Core）", "被移出工作集但內容仍在記憶體的頁面。";
    SysModified = "sys_modified_bytes", "Modified 清單", Bytes, System, Direct,
        "PDH Memory\\Modified Page List Bytes", "被移出工作集、尚未寫回磁碟的頁面。";
    SysCpu = "sys_cpu_pct", "CPU（系統）", Percent, System, Direct,
        "GetSystemTimes 差分", "非閒置時間比例。";
    SysGpuUtil = "sys_gpu_util_pct", "GPU（系統）", Percent, System, Direct,
        "PDH GPU Engine\\Utilization Percentage，各引擎加總後取最大", "多顯示卡時取最忙的一個引擎。";
    SysGpuDedicated = "sys_gpu_dedicated_bytes", "專用 GPU 記憶體（全部）", Bytes, System, Direct,
        "PDH GPU Adapter Memory\\Dedicated Usage", "所有顯示卡合計，用來檢查行程計數器是否誤報。";
    SysGpuShared = "sys_gpu_shared_bytes", "共享 GPU 記憶體（全部）", Bytes, System, Direct,
        "PDH GPU Adapter Memory\\Shared Usage", "所有顯示卡合計。";
    DiskRead = "disk_read_bytes_per_s", "磁碟讀取", BytesPerSec, Disk, Direct,
        "PDH PhysicalDisk\\Disk Read Bytes/sec", "遊戲所在實體磁碟的總流量，含其他行程。";
    DiskWrite = "disk_write_bytes_per_s", "磁碟寫入", BytesPerSec, Disk, Direct,
        "PDH PhysicalDisk\\Disk Write Bytes/sec", "同上。";
    DiskReadLatency = "disk_read_latency_ms", "磁碟讀取延遲", Millis, Disk, Direct,
        "PDH PhysicalDisk\\Avg. Disk sec/Read", "該秒內的平均值，看不到單次尖峰。該秒沒有讀取時為 unavailable，不記為 0。";
    DiskWriteLatency = "disk_write_latency_ms", "磁碟寫入延遲", Millis, Disk, Direct,
        "PDH PhysicalDisk\\Avg. Disk sec/Write", "同上。";
    ChkPdhWs = "chk_pdh_working_set_bytes", "Working Set（第二來源）", Bytes, Check, Direct,
        "PDH Process\\Working Set", "與 GetProcessMemoryInfo 對照，不用於分析。";
    ChkPdhPrivateBytes = "chk_pdh_private_bytes", "Private Bytes（第二來源）", Bytes, Check, Direct,
        "PDH Process\\Private Bytes", "與 GetProcessMemoryInfo 對照，不用於分析。";
}

pub const COUNT: usize = METRICS_LEN;
const METRICS_LEN: usize = M::ChkPdhPrivateBytes as usize + 1;

impl M {
    pub fn def(self) -> &'static MetricDef {
        &METRICS[self as usize]
    }
    pub fn from_id(id: &str) -> Option<M> {
        ALL.iter().copied().find(|m| m.def().id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_consistent() {
        assert_eq!(METRICS.len(), COUNT);
        let mut ids: Vec<_> = METRICS.iter().map(|d| d.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), COUNT, "指標 id 不可重複");
        for m in ALL {
            assert_eq!(M::from_id(m.def().id), Some(*m));
            assert!(!m.def().source.is_empty());
        }
    }

    #[test]
    fn spec_metrics_all_present() {
        // 研究規格列出的監測項目，每一項至少要有一個對應欄位。
        for id in [
            "proc_working_set_bytes",
            "proc_private_working_set_bytes",
            "proc_private_bytes",
            "sys_commit_bytes",
            "sys_commit_limit_bytes",
            "sys_available_physical_bytes",
            "proc_page_faults_per_s",
            "proc_hard_faults_per_s",
            "sys_memory_compression_ws_bytes",
            "proc_gpu_dedicated_bytes",
            "proc_gpu_shared_bytes",
            "disk_read_bytes_per_s",
            "disk_write_bytes_per_s",
            "disk_read_latency_ms",
            "disk_write_latency_ms",
            "proc_cpu_pct",
            "sys_cpu_pct",
            "proc_gpu_util_pct",
            "sys_gpu_util_pct",
        ] {
            assert!(M::from_id(id).is_some(), "缺少 {id}");
        }
    }
}
