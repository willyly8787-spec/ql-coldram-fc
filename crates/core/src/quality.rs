//! 資料可信度檢查。每項檢查都有明確門檻；無法判定時回報「無法判定」，不當成通過。
//!
//! 門檻是工程上的合理值，不是統計檢定，全部列在報告中供複核。

use crate::metrics::{ALL, M};
use crate::model::*;
use crate::run::Run;
use crate::stats;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pass,
    Warn,
    Fail,
    Unknown,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Pass => "通過",
            Status::Warn => "注意",
            Status::Fail => "未通過",
            Status::Unknown => "無法判定",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub title: &'static str,
    pub status: Status,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Coverage {
    pub metric: &'static str,
    /// 遊戲執行期間的有效樣本數
    pub valid: usize,
    pub total: usize,
    /// 取不到的原因與筆數，由多到少
    pub reasons: Vec<(String, usize)>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Quality {
    pub checks: Vec<Check>,
    pub coverage: Vec<Coverage>,
}

impl Quality {
    pub fn check(&self, id: &str) -> Option<&Check> {
        self.checks.iter().find(|c| c.id == id)
    }
}

pub const HANDLE_OK: &str = "query_limited";

/// 兩個來源讀取時刻不同，記憶體快速變動時本來就會有差距，因此看中位數。
const CROSS_WARN: f64 = 0.02;
const CROSS_FAIL: f64 = 0.10;

pub fn coverage(run: &Run) -> Vec<Coverage> {
    let has_game = run.samples.iter().any(|s| s.phase == Phase::Game);
    let set: Vec<&Sample> = run.samples.iter().filter(|s| !has_game || s.phase == Phase::Game).collect();
    ALL.iter()
        .map(|m| {
            let mut reasons: Vec<(String, usize)> = Vec::new();
            let mut valid = 0;
            for s in &set {
                match s.values.get(*m) {
                    Ok(_) => valid += 1,
                    Err(e) => {
                        let t = e.to_string();
                        match reasons.iter_mut().find(|r| r.0 == t) {
                            Some(r) => r.1 += 1,
                            None => reasons.push((t, 1)),
                        }
                    }
                }
            }
            reasons.sort_by_key(|r| std::cmp::Reverse(r.1));
            Coverage { metric: m.def().id, valid, total: set.len(), reasons }
        })
        .collect()
}

pub fn assess(run: &Run) -> Quality {
    let mut c: Vec<Check> = Vec::new();
    let mut add = |id, title, status, detail: String| c.push(Check { id, title, status, detail });

    // 資料來源
    match run.meta.origin {
        Origin::Live => add(
            "origin",
            "資料來源",
            Status::Pass,
            format!("即時監測 {}。工具只比對執行檔名稱，無法確認是不是遊戲本體。", run.meta.game.exe),
        ),
        Origin::Selftest => add(
            "origin",
            "資料來源",
            Status::Fail,
            "這是工具自我測試的紀錄，監測對象是本工具的已知負載，不是遊戲。".into(),
        ),
        Origin::Synthetic => {
            add("origin", "資料來源", Status::Fail, "這是程式產生的測試資料，不是任何實測結果。".into())
        }
    }
    match &run.meta.host.compat_layer {
        _ if run.meta.origin == Origin::Synthetic => {
            add("platform", "執行環境", Status::Unknown, "合成資料沒有執行環境。".into())
        }
        Some(l) => add("platform", "執行環境", Status::Fail, format!("在 {l} 上執行，數值不代表 Windows 11 的行為。")),
        None => match (run.meta.host.os_build, run.meta.host.os_server) {
            (Some(b), Some(true)) => add(
                "platform",
                "執行環境",
                Status::Warn,
                format!("Windows Server，組建 {b}。不是 Windows 11，超出本專案設定的平台範圍。"),
            ),
            (Some(b), Some(false)) if b >= 22000 => {
                add("platform", "執行環境", Status::Pass, format!("Windows 11，組建 {b}。"))
            }
            (Some(b), None) if b >= 22000 => add(
                "platform",
                "執行環境",
                Status::Unknown,
                format!("組建 {b}，但沒有記錄是 Windows 11 還是 Windows Server。"),
            ),
            (Some(b), _) => add(
                "platform",
                "執行環境",
                Status::Warn,
                format!("組建 {b} 不是 Windows 11，超出本專案設定的平台範圍。"),
            ),
            (None, _) => add("platform", "執行環境", Status::Unknown, "沒有記錄作業系統組建編號。".into()),
        },
    }

    // 採樣間隔
    let dts: Vec<f64> = run.samples.iter().filter_map(|s| s.dt_ms).collect();
    let missed: u64 =
        run.events.iter().map(|e| if let EventKind::MissedTicks { count } = e.kind { count } else { 0 }).sum();
    match stats::summary(&dts) {
        Some(s) => {
            let iv = run.meta.interval_ms as f64;
            let off = (s.median - iv).abs() / iv;
            let miss_ratio = missed as f64 / (dts.len() as f64 + missed as f64);
            let status = if off > 0.05 || miss_ratio > 0.05 {
                Status::Fail
            } else if off > 0.01 || missed > 0 || s.max > iv * 1.5 {
                Status::Warn
            } else {
                Status::Pass
            };
            add(
                "interval",
                "採樣間隔",
                status,
                format!(
                    "中位數 {:.0} ms，95 百分位 {:.0} ms，最大 {:.0} ms，漏採 {missed} 次。",
                    s.median, s.p95, s.max
                ),
            );
        }
        None => add("interval", "採樣間隔", Status::Unknown, "樣本不足兩筆。".into()),
    }

    // 牆上時鐘是否被調整
    if let (Some(a), Some(b)) = (run.samples.first(), run.samples.last()) {
        let drift = (b.utc_ms - a.utc_ms) - (b.t_ms - a.t_ms);
        add(
            "clock",
            "時鐘一致性",
            if drift.abs() <= 2000 { Status::Pass } else { Status::Warn },
            format!("系統時間與單調時鐘相差 {drift} ms。分析一律使用單調時鐘。"),
        );
    }

    // 監測工具自身負擔
    let cost: Vec<f64> = run.samples.iter().map(|s| s.collect_us as f64 / 1000.0).collect();
    if let Some(s) = stats::summary(&cost) {
        add(
            "overhead",
            "監測工具負擔",
            if s.p95 <= 100.0 {
                Status::Pass
            } else if s.p95 <= 300.0 {
                Status::Warn
            } else {
                Status::Fail
            },
            format!("每次採樣耗時中位數 {:.1} ms，95 百分位 {:.1} ms。此為經過時間，不是 CPU 時間。", s.median, s.p95),
        );
    }

    // 物理上不可能的數值
    let total = run.meta.host.total_physical_bytes.map(|v| v as f64);
    let mut bad: Vec<String> = Vec::new();
    let mut tested = 0usize;
    let mut rule = |name: &str, f: &dyn Fn(&Readings) -> Option<bool>| {
        let r: Vec<bool> = run.samples.iter().filter_map(|s| f(&s.values)).collect();
        tested += r.len();
        let n = r.iter().filter(|ok| !**ok).count();
        if n > 0 {
            bad.push(format!("{name}（{n} 筆）"));
        }
    };
    let le = |a: Option<f64>, b: Option<f64>, tol: f64| Some(a? <= b? * (1.0 + tol));
    rule("Private Working Set 大於 Working Set", &|v| le(v.value(M::ProcPrivateWs), v.value(M::ProcWs), 0.01));
    rule("System Commit 大於 Commit Limit", &|v| le(v.value(M::SysCommit), v.value(M::SysCommitLimit), 0.0));
    rule("可用實體記憶體大於實體記憶體總量", &|v| le(v.value(M::SysAvailable), total, 0.0));
    rule("Working Set 大於實體記憶體總量", &|v| le(v.value(M::ProcWs), total, 0.0));
    // 有些環境的 API 會回報成功卻固定給 0
    rule("Working Set 不為 0 但 Private Bytes 為 0", &|v| {
        Some(!(v.value(M::ProcWs)? > 0.0 && v.value(M::ProcPrivateBytes)? == 0.0))
    });
    rule("CPU 使用率超出 0 到 100%", &|v| v.value(M::SysCpu).map(|x| (0.0..=100.5).contains(&x)));
    // 行程時間以排程刻度更新，單秒可能略高於 100%
    rule("遊戲 CPU 使用率超出 0 到 105%", &|v| v.value(M::ProcCpu).map(|x| (0.0..=105.0).contains(&x)));
    add(
        "invariants",
        "數值合理性",
        if tested == 0 {
            Status::Unknown
        } else if bad.is_empty() {
            Status::Pass
        } else {
            Status::Fail
        },
        if tested == 0 {
            "沒有可檢查的樣本。".into()
        } else if bad.is_empty() {
            format!("完成 {tested} 次檢查，沒有互相矛盾的數值。")
        } else {
            format!("發現矛盾：{}。", bad.join("、"))
        },
    );

    // 兩個獨立來源對照
    for (id, title, a, b) in [
        ("cross_ws", "Working Set 雙來源對照", M::ProcWs, M::ChkPdhWs),
        ("cross_private", "Private Bytes 雙來源對照", M::ProcPrivateBytes, M::ChkPdhPrivateBytes),
    ] {
        if run.meta.game.handle_access != HANDLE_OK {
            add(id, title, Status::Unknown, "沒有取得行程控制代碼，兩邊都來自 PDH，無法互相驗證。".into());
            continue;
        }
        let d: Vec<f64> = run
            .samples
            .iter()
            .filter_map(|s| {
                let (x, y) = (s.values.value(a)?, s.values.value(b)?);
                (x > 0.0).then(|| (x - y).abs() / x)
            })
            .collect();
        match stats::summary(&d) {
            Some(s) if s.n >= 5 => add(
                id,
                title,
                if s.median <= CROSS_WARN {
                    Status::Pass
                } else if s.median <= CROSS_FAIL {
                    Status::Warn
                } else {
                    Status::Fail
                },
                format!(
                    "比對 {} 筆，相對差中位數 {:.2}%，最大 {:.2}%。門檻：2% 注意、10% 未通過。",
                    s.n,
                    s.median * 100.0,
                    s.max * 100.0
                ),
            ),
            _ => add(id, title, Status::Unknown, "第二來源的有效樣本不足 5 筆。".into()),
        }
    }

    // GPU 計數器已知誤報：行程值不應大於整體值
    let gpu: Vec<bool> = run
        .samples
        .iter()
        .filter_map(|s| le(s.values.value(M::ProcGpuDedicated), s.values.value(M::SysGpuDedicated), 0.05))
        .collect();
    let over = gpu.iter().filter(|ok| !**ok).count();
    add(
        "gpu_counter",
        "GPU 計數器誤報檢查",
        if gpu.is_empty() {
            Status::Unknown
        } else if over == 0 {
            Status::Pass
        } else {
            Status::Fail
        },
        if gpu.is_empty() {
            "沒有可對照的 GPU 計數器。".into()
        } else if over == 0 {
            format!("比對 {} 筆，遊戲的專用 GPU 記憶體都沒有超過整體值。這只能排除明顯誤報。", gpu.len())
        } else {
            format!("{over} 筆的遊戲值超過整體值，符合微軟 KB 4490156 描述的誤報，請勿採用該欄位。")
        },
    );

    // 執行期間的警告
    let mut warns: Vec<String> = run.load_warnings.clone();
    warns.extend(run.events.iter().filter_map(|e| match &e.kind {
        EventKind::Warning { message } => Some(message.clone()),
        _ => None,
    }));
    warns.dedup();
    if !warns.is_empty() {
        add("warnings", "執行期間警告", Status::Warn, warns.join("；"));
    }

    Quality { checks: c, coverage: coverage(run) }
}
