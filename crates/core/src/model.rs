//! 樣本、事件與實驗中繼資料。

use crate::metrics::{COUNT, M};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// CSV 與 JSON 中代表「取不到」的固定字樣。
pub const UNAVAILABLE: &str = "unavailable";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// 遊戲未執行（遊戲前、遊戲後的樣本）
    ProcessNotRunning,
    /// 差分型指標的第一筆樣本
    WarmingUp,
    AccessDenied,
    /// 這台電腦沒有該計數器
    CounterMissing,
    /// 計數器存在，但沒有對應這個行程或磁碟的實例
    InstanceNotFound,
    /// 該秒沒有任何 I/O，因此延遲沒有定義
    NoIoInInterval,
    /// 需要使用者另外啟用
    NotEnabled,
    NotSupported,
    ApiError,
    /// 計數器倒退，差分沒有意義
    CounterReset,
    /// 紀錄檔裡找不到原因
    Unknown,
}

impl Code {
    pub fn label(self) -> &'static str {
        match self {
            Code::ProcessNotRunning => "遊戲未執行",
            Code::WarmingUp => "第一筆樣本，尚無法計算差分",
            Code::AccessDenied => "權限不足",
            Code::CounterMissing => "系統沒有這個效能計數器",
            Code::InstanceNotFound => "找不到對應的計數器實例",
            Code::NoIoInInterval => "該秒沒有 I/O",
            Code::NotEnabled => "未啟用",
            Code::NotSupported => "此環境不支援",
            Code::ApiError => "API 回報錯誤",
            Code::CounterReset => "計數器倒退",
            Code::Unknown => "未記錄原因",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reason {
    pub code: Code,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

impl Reason {
    pub fn new(code: Code, detail: impl Into<String>) -> Self {
        Reason { code, detail: detail.into() }
    }
}

impl From<Code> for Reason {
    fn from(code: Code) -> Self {
        Reason { code, detail: String::new() }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            f.write_str(self.code.label())
        } else {
            write!(f, "{}（{}）", self.code.label(), self.detail)
        }
    }
}

/// 一次讀數：要嘛是數值，要嘛是附原因的「取不到」。沒有第三種狀態。
pub type Reading = Result<f64, Reason>;

#[derive(Clone, Debug, PartialEq)]
pub struct Readings(Vec<Reading>);

impl Readings {
    pub fn all_unavailable(reason: Reason) -> Self {
        Readings(vec![Err(reason); COUNT])
    }
    pub fn from_vec(v: Vec<Reading>) -> Self {
        assert_eq!(v.len(), COUNT);
        Readings(v)
    }
    pub fn set(&mut self, m: M, r: Reading) {
        // 非有限值一律視為錯誤，不寫進紀錄。
        self.0[m as usize] = match r {
            Ok(v) if !v.is_finite() => Err(Reason::new(Code::ApiError, "非有限數值")),
            other => other,
        };
    }
    pub fn get(&self, m: M) -> &Reading {
        &self.0[m as usize]
    }
    pub fn value(&self, m: M) -> Option<f64> {
        self.0[m as usize].as_ref().ok().copied()
    }
    pub fn iter(&self) -> impl Iterator<Item = &Reading> {
        self.0.iter()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// 偵測到遊戲之前
    Pre,
    Game,
    /// 遊戲結束之後
    Post,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Pre => "pre",
            Phase::Game => "game",
            Phase::Post => "post",
        }
    }
    pub fn parse(s: &str) -> Option<Phase> {
        match s {
            "pre" => Some(Phase::Pre),
            "game" => Some(Phase::Game),
            "post" => Some(Phase::Post),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Phase::Pre => "遊戲前",
            Phase::Game => "遊戲中",
            Phase::Post => "遊戲後",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Sample {
    pub seq: u64,
    /// 單調時鐘，自本次紀錄第一筆樣本起算
    pub t_ms: i64,
    pub utc_ms: i64,
    pub phase: Phase,
    /// 0 代表尚未標記；每標記一次加一
    pub scene_index: u32,
    pub scene: String,
    /// 與前一筆的實際間隔；第一筆沒有
    pub dt_ms: Option<f64>,
    /// 本次採樣花費的時間，用來估計監測工具自身負擔
    pub collect_us: u64,
    pub values: Readings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    Scene {
        index: u32,
        label: String,
        via: String,
    },
    ProcessStart {
        exe: String,
        pid: u32,
    },
    ProcessExit {
        exe: String,
        pid: u32,
    },
    Availability {
        metric: String,
        seq: u64,
        available: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<Reason>,
    },
    MissedTicks {
        count: u64,
    },
    Warning {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub t_ms: i64,
    pub utc_ms: i64,
    #[serde(flatten)]
    pub kind: EventKind,
}

/// 資料來源。只有 `Live` 是遊戲實測。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// 監測真實遊戲行程
    Live,
    /// 監測本工具自己的已知負載子行程
    Selftest,
    /// 程式產生的測試資料
    Synthetic,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    pub os: String,
    pub os_build: Option<u32>,
    /// 是否為 Windows Server；組建編號與 Windows 11 重疊，必須分開記錄
    pub os_server: Option<bool>,
    /// 在 Wine 等相容層上執行時填入名稱與版本
    pub compat_layer: Option<String>,
    pub cpu: Option<String>,
    pub logical_cpus: Option<u32>,
    pub total_physical_bytes: Option<u64>,
    pub gpus: Vec<String>,
    pub pagefiles: Vec<String>,
    pub elevated: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameInfo {
    /// FC26 或 FC27；自我測試時為 selftest
    pub title: String,
    pub exe: String,
    pub pid: u32,
    /// 遊戲所在的實體磁碟編號
    pub disk_number: Option<u32>,
    /// 由裝置回報是否有尋軌延遲推得；true 為固態硬碟
    pub disk_is_ssd: Option<bool>,
    pub handle_access: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub schema_version: u32,
    pub tool_version: String,
    pub run_id: String,
    pub origin: Origin,
    pub start_utc_ms: i64,
    pub utc_offset_min: i32,
    pub interval_ms: u64,
    /// 實驗條件標籤，比較時以此分組
    #[serde(default)]
    pub condition: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub tags: BTreeMap<String, String>,
    pub game: GameInfo,
    pub host: Host,
    #[serde(default)]
    pub etw_enabled: bool,
}

/// 整數值不帶小數，其餘保留 4 位小數。
pub fn fmt_number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 9.0e15 {
        format!("{}", v as i64)
    } else {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

pub fn json_number(v: f64) -> serde_json::Value {
    if v.fract() == 0.0 && v.abs() < 9.0e15 {
        serde_json::Value::from(v as i64)
    } else {
        serde_json::Value::from((v * 1e4).round() / 1e4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_finite_becomes_unavailable() {
        let mut r = Readings::all_unavailable(Code::WarmingUp.into());
        r.set(M::ProcCpu, Ok(f64::NAN));
        r.set(M::SysCpu, Ok(f64::INFINITY));
        assert!(r.get(M::ProcCpu).is_err());
        assert!(r.get(M::SysCpu).is_err());
        r.set(M::SysCpu, Ok(0.0));
        assert_eq!(r.value(M::SysCpu), Some(0.0));
    }

    #[test]
    fn number_format_keeps_byte_precision() {
        assert_eq!(fmt_number(8_589_934_593.0), "8589934593");
        assert_eq!(fmt_number(12.5), "12.5");
        assert_eq!(fmt_number(0.33333), "0.3333");
        assert_eq!(fmt_number(1e-9), "0");
    }
}
