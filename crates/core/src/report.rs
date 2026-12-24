//! 單次實驗的離線 HTML 報告。

use crate::html::{self, esc, Table, GIB, MIB};
use crate::metrics::{Scope, Unit, M, METRICS};
use crate::model::*;
use crate::quality::{self, Quality};
use crate::run::Run;
use crate::segments::{self, Segment};
use crate::timefmt;
use serde_json::{json, Map, Value};

pub struct ChartDef {
    pub title: &'static str,
    pub unit: &'static str,
    pub metrics: &'static [M],
    pub note: &'static str,
}

pub const CHARTS: &[ChartDef] = &[
    ChartDef {
        title: "遊戲記憶體",
        unit: "GiB",
        metrics: &[M::ProcWs, M::ProcPrivateWs, M::ProcPrivateBytes],
        note: "Working Set 是駐留在實體記憶體的量；Private Bytes 是認可量，兩者意義不同。",
    },
    ChartDef {
        title: "系統實體記憶體",
        unit: "GiB",
        metrics: &[M::SysAvailable, M::SysStandby, M::SysModified],
        note: "Available 已包含 Standby。",
    },
    ChartDef { title: "系統認可量", unit: "GiB", metrics: &[M::SysCommit, M::SysCommitLimit], note: "" },
    ChartDef {
        title: "壓縮存放區與分頁檔",
        unit: "GiB",
        metrics: &[M::SysCompression, M::SysPagefileUsed],
        note: "兩者都屬全系統。壓縮存放區為間接推測值。",
    },
    ChartDef {
        title: "遊戲頁面錯誤（軟、硬合計）", unit: "次/秒", metrics: &[M::ProcPageFaults], note: ""
    },
    ChartDef {
        title: "硬錯誤",
        unit: "次/秒",
        metrics: &[M::ProcHardFaults, M::SysPageReads],
        note: "系統值是為解決硬錯誤而讀磁碟的次數，不能直接歸因於遊戲。",
    },
    ChartDef {
        title: "GPU 記憶體",
        unit: "GiB",
        metrics: &[M::ProcGpuDedicated, M::ProcGpuShared, M::SysGpuDedicated],
        note: "",
    },
    ChartDef { title: "CPU 使用率", unit: "%", metrics: &[M::ProcCpu, M::SysCpu], note: "" },
    ChartDef { title: "GPU 使用率", unit: "%", metrics: &[M::ProcGpuUtil, M::SysGpuUtil], note: "" },
    ChartDef {
        title: "磁碟流量",
        unit: "MiB/s",
        metrics: &[M::DiskRead, M::DiskWrite],
        note: "遊戲所在實體磁碟，含其他行程。",
    },
    ChartDef {
        title: "磁碟延遲",
        unit: "ms",
        metrics: &[M::DiskReadLatency, M::DiskWriteLatency],
        note: "每秒平均值。沒有 I/O 的秒數留白，不畫成 0。",
    },
];

fn scale(unit: Unit) -> f64 {
    match unit {
        Unit::Bytes => GIB,
        Unit::BytesPerSec => MIB,
        _ => 1.0,
    }
}

pub fn chart_values(run: &Run, m: M) -> Vec<Value> {
    let k = scale(m.def().unit);
    run.samples.iter().map(|s| s.values.value(m).map_or(Value::Null, |v| json_number(v / k))).collect()
}

/// 報告最上方的警示。非實測資料必須在最顯眼的位置標明。
pub fn banners(meta: &Meta) -> String {
    let mut b = String::new();
    let mut add = |t: &str| b.push_str(&format!("<p class=\"banner\" role=\"alert\">{}</p>", esc(t)));
    match meta.origin {
        Origin::Synthetic => add("合成測試資料，不是實測結果。數值由程式產生，不可引用。"),
        Origin::Selftest => add("工具自我測試紀錄，監測對象不是遊戲。"),
        Origin::Live => {}
    }
    if let Some(l) = &meta.host.compat_layer {
        add(&format!("在 {l} 上執行，不是 Windows 實機，數值不可用於研究結論。"));
    }
    b
}

fn facts(run: &Run, segs: &[Segment]) -> String {
    let m = &run.meta;
    let mut rows: Vec<(&str, String)> = vec![
        ("監測對象", format!("{}（{}，PID {}）", m.game.title, m.game.exe, m.game.pid)),
        ("開始時間", timefmt::local(m.start_utc_ms, m.utc_offset_min)),
        ("紀錄長度", format!("{}，共 {} 筆樣本", timefmt::duration(run.duration_ms()), run.samples.len())),
    ];
    if !m.condition.is_empty() {
        rows.push(("實驗條件", m.condition.clone()));
    }
    if !m.note.is_empty() {
        rows.push(("備註", m.note.clone()));
    }
    for (k, v) in &m.tags {
        rows.push(("標籤", format!("{k}：{v}")));
    }
    let h = &m.host;
    rows.push(("作業系統", h.os.clone()));
    if let Some(c) = &h.cpu {
        rows.push((
            "處理器",
            format!("{c}{}", h.logical_cpus.map_or(String::new(), |n| format!("，{n} 個邏輯處理器"))),
        ));
    }
    if !h.gpus.is_empty() {
        rows.push(("顯示卡", h.gpus.join("、")));
    }
    if let Some(t) = h.total_physical_bytes {
        rows.push(("實體記憶體", html::bytes(t as f64)));
    }
    rows.push(("分頁檔", if h.pagefiles.is_empty() { UNAVAILABLE.into() } else { h.pagefiles.join("、") }));
    rows.push((
        "遊戲磁碟",
        match (m.game.disk_number, m.game.disk_is_ssd) {
            (Some(n), Some(true)) => format!("實體磁碟 {n}（固態）"),
            (Some(n), Some(false)) => format!("實體磁碟 {n}（傳統硬碟）"),
            (Some(n), None) => format!("實體磁碟 {n}（類型 unavailable）"),
            _ => UNAVAILABLE.into(),
        },
    ));
    if let Some(all) = segs.first() {
        for (k, id) in [("Working Set 最高", M::ProcWs), ("Private Bytes 最高", M::ProcPrivateBytes)] {
            rows.push((k, all.stat(id).map_or_else(|| UNAVAILABLE.into(), |s| html::bytes(s.max))));
        }
        rows.push((
            "可用實體記憶體最低",
            all.stat(M::SysAvailable).map_or_else(|| UNAVAILABLE.into(), |s| html::bytes(s.min)),
        ));
    }
    let mut o = String::from("<dl>");
    for (k, v) in rows {
        o.push_str(&format!("<div><dt>{}</dt><dd>{}</dd></div>", esc(k), esc(&v)));
    }
    o + "</dl>"
}

/// 判讀門檻：小於此值視為沒有明顯變化。
pub const NOTABLE_BYTES: f64 = 256.0 * MIB;

/// 依同場景差值產生文字判讀，只描述數據能支持的部分。
pub fn interpret(ws: Option<f64>, private_bytes: Option<f64>) -> &'static str {
    let (Some(ws), Some(pb)) = (ws, private_bytes) else {
        return "有效樣本不足，無法比較。";
    };
    match (ws >= NOTABLE_BYTES, pb >= NOTABLE_BYTES) {
        (true, true) => "駐留量與認可量都增加：遊戲仍持有較多記憶體，尚未釋放。",
        (true, false) => {
            "駐留量增加，但認可量沒有同步增加：增加的部分可能是共享或檔案對應頁，也可能是先前已認可、後來才觸碰的頁面。"
        }
        (false, true) => "認可量增加，但駐留量沒有同步增加：部分記憶體已不在工作集內，或尚未觸碰。",
        (false, false) => "沒有超過門檻的增加。",
    }
}

fn same_scene_html(segs: &[Segment]) -> String {
    let rows = segments::same_scene(segs);
    if rows.is_empty() {
        return "<p>沒有任何場景出現兩次以上，無法比較場景前後的差異。建議在比賽前後都標記同一個場景（例如主選單），各停留至少 30 秒。</p>".into();
    }
    let ms = segments::RETENTION_METRICS;
    let mut heads: Vec<String> = ["場景", "開始", "長度"].map(String::from).to_vec();
    heads.extend(ms.iter().map(|m| m.def().name.to_string()));
    let mut t = Table::new("同一場景各次出現的尾段中位數，括號內為與第一次的差值", &heads, 3);
    let mut notes = String::new();
    for r in &rows {
        let mut c = vec![
            esc(&format!("{} 第 {} 次", r.label, r.occurrence)),
            timefmt::duration(r.start_ms),
            timefmt::duration(r.duration_ms),
        ];
        for v in &r.values {
            let mut s = html::opt(v.tail_median, Unit::Bytes);
            if let Some(d) = v.delta_from_first {
                s.push_str(&format!("<br><span class=\"delta\">({})</span>", html::signed(d, Unit::Bytes)));
            }
            c.push(s);
        }
        t.row(&c, 3);
        if r.occurrence > 1 {
            let d = |m: M| r.values.iter().find(|v| v.metric == m.def().id).and_then(|v| v.delta_from_first);
            notes.push_str(&format!(
                "<li>{}：{}</li>",
                esc(&format!("{} 第 {} 次", r.label, r.occurrence)),
                interpret(d(M::ProcWs), d(M::ProcPrivateBytes))
            ));
        }
    }
    format!(
        "{}<ul>{notes}</ul><p class=\"note\">尾段是每段最後 30 秒，至少需 10 筆有效樣本。變化門檻為 256 MiB，由本工具設定，不是統計檢定。</p>",
        t.done()
    )
}

fn segment_table(segs: &[Segment]) -> String {
    let cols: &[(M, &str)] = &[
        (M::ProcWs, "Working Set"),
        (M::ProcPrivateWs, "Private WS"),
        (M::ProcPrivateBytes, "Private Bytes"),
        (M::SysAvailable, "可用實體記憶體"),
        (M::ProcPageFaults, "Page Faults"),
        (M::SysPageReads, "系統硬錯誤讀取"),
        (M::ProcCpu, "CPU（遊戲）"),
        (M::ProcGpuUtil, "GPU（遊戲）"),
        (M::ProcGpuDedicated, "專用 GPU 記憶體"),
        (M::DiskRead, "磁碟讀取"),
    ];
    let mut heads: Vec<String> = ["場景", "開始", "長度"].map(String::from).to_vec();
    heads.extend(cols.iter().map(|c| c.1.to_string()));
    let mut t = Table::new("各場景中位數", &heads, 3);
    for s in segs {
        let name =
            if s.phase == Phase::Game && segs.iter().filter(|x| x.label == s.label && x.phase == s.phase).count() > 1 {
                format!("{} 第 {} 次", s.name(), s.occurrence)
            } else {
                s.name()
            };
        let mut c = vec![esc(&name), timefmt::duration(s.start_ms), timefmt::duration(s.duration_ms())];
        c.extend(cols.iter().map(|(m, _)| html::opt(s.stat(*m).map(|x| x.median), m.def().unit)));
        t.row(&c, 3);
    }
    t.done()
}

fn quality_html(q: &Quality) -> String {
    let mut t = Table::new("各項門檻為工程設定值，不是統計檢定", &["項目", "結果", "說明"].map(String::from), 9);
    for c in &q.checks {
        let class = serde_json::to_value(c.status).expect("可序列化");
        t.row(
            &[
                esc(c.title),
                format!("<span class=\"st {}\">{}</span>", class.as_str().unwrap_or(""), c.status.label()),
                esc(&c.detail),
            ],
            9,
        );
    }
    t.done()
}

fn metric_html(run: &Run, q: &Quality) -> String {
    let game: Vec<&Sample> = {
        let g: Vec<&Sample> = run.samples.iter().filter(|s| s.phase == Phase::Game).collect();
        if g.is_empty() {
            run.samples.iter().collect()
        } else {
            g
        }
    };
    let mut t = Table::new(
        "所有指標的可用性與遊戲期間統計",
        &["指標", "範圍", "證據", "取得率", "最小", "中位數", "95 百分位", "最大", "來源與限制"].map(String::from),
        9,
    );
    for (i, d) in METRICS.iter().enumerate() {
        let c = &q.coverage[i];
        let vals: Vec<f64> = game.iter().filter_map(|s| s.values.value(crate::metrics::ALL[i])).collect();
        let s = crate::stats::summary(&vals);
        let cov = if c.valid == 0 {
            "<span class=\"na\">unavailable</span>".to_string()
        } else {
            format!("{:.1}%", c.valid as f64 / c.total as f64 * 100.0)
        };
        let mut note = format!("{}。{}", d.source, d.note);
        if let Some((r, n)) = c.reasons.first() {
            note.push_str(&format!(" 取不到的主要原因：{r}，{n} 筆。"));
        }
        let f = |g: fn(&crate::stats::Summary) -> f64| html::opt(s.as_ref().map(g), d.unit);
        t.row(
            &[
                esc(d.name),
                d.scope.label().into(),
                d.evidence.label().into(),
                cov,
                f(|s| s.min),
                f(|s| s.median),
                f(|s| s.p95),
                f(|s| s.max),
                format!("<span class=\"src\">{}</span>", esc(&note)),
            ],
            9,
        );
    }
    t.done()
}

fn events_html(run: &Run) -> String {
    let mut t = Table::new("時間為紀錄開始後的經過時間", &["時間", "內容"].map(String::from), 9);
    let mut n = 0;
    for e in &run.events {
        let text = match &e.kind {
            EventKind::Scene { label, via, .. } => format!("場景：{label}（{via}）"),
            EventKind::ProcessStart { exe, pid } => format!("偵測到 {exe}，PID {pid}"),
            EventKind::ProcessExit { exe, pid } => format!("{exe} 已結束，PID {pid}"),
            EventKind::MissedTicks { count } => format!("漏採 {count} 次"),
            EventKind::Warning { message } => format!("警告：{message}"),
            EventKind::Availability { .. } => continue,
        };
        n += 1;
        t.row(&[timefmt::duration(e.t_ms), esc(&text)], 9);
    }
    if n == 0 {
        return "<p>沒有事件。</p>".into();
    }
    t.done()
}

/// 圖表容器。`first_reason` 用於整張圖都沒有資料時顯示原因。
fn charts_html(q: &Quality) -> String {
    let mut o = String::new();
    for (i, c) in CHARTS.iter().enumerate() {
        let missing: Vec<String> = c
            .metrics
            .iter()
            .filter_map(|m| {
                let cov = &q.coverage[*m as usize];
                (cov.valid == 0).then(|| {
                    let why = cov.reasons.first().map_or("未記錄原因", |r| r.0.as_str());
                    format!("{}：unavailable，{why}", m.def().name)
                })
            })
            .collect();
        o.push_str(&format!(
            "<figure><figcaption>{}<span class=\"unit\">{}</span></figcaption>",
            esc(c.title),
            esc(c.unit)
        ));
        if missing.len() < c.metrics.len() {
            o.push_str(&format!("<div class=\"chart\" data-chart=\"{i}\"></div>"));
        }
        for m in &missing {
            o.push_str(&format!("<p class=\"missing\">{}</p>", esc(m)));
        }
        if !c.note.is_empty() {
            o.push_str(&format!("<p class=\"note\">{}</p>", esc(c.note)));
        }
        o.push_str("</figure>");
    }
    o
}

pub fn payload(run: &Run, q: &Quality) -> Value {
    let mut data = Map::new();
    let mut charts = Vec::new();
    for c in CHARTS {
        let mut series = Vec::new();
        for (slot, m) in c.metrics.iter().enumerate() {
            if q.coverage[*m as usize].valid == 0 {
                continue;
            }
            data.entry(m.def().id).or_insert_with(|| chart_values(run, *m).into());
            // 顏色跟著指標在圖中的固定位置，缺少某一條線時其他線不換色
            series.push(json!({"name": m.def().name, "key": m.def().id, "t": 0, "slot": slot + 1}));
        }
        charts.push(json!({"title": c.title, "unit": c.unit, "series": series, "legend": c.metrics.len() > 1}));
    }
    let scenes: Vec<Value> = segments::build(run)
        .iter()
        .map(|s| json!({"label": s.name(), "phase": s.phase, "start": s.start_ms, "end": s.end_ms}))
        .collect();
    json!({
        "times": [run.samples.iter().map(|s| s.t_ms).collect::<Vec<_>>()],
        "data": data, "charts": charts, "scenes": scenes,
        // 相鄰樣本超過此間隔就斷線，不連過空白
        "gap": run.meta.interval_ms * 5 / 2,
    })
}

const LIMITS: &str = "<ul>\
<li>Working Set 高，只表示頁面駐留在實體記憶體，不表示遊戲正在使用。本工具無法判定哪些頁面是冷頁。</li>\
<li>Windows 沒有公開 API 能以唯讀方式取得其他行程的逐頁存取紀錄。</li>\
<li>Memory Compression 只有全系統的推估值，無法得知遊戲被壓縮了多少。</li>\
<li>每秒採樣一次，看不到短於一秒的尖峰。</li>\
<li>本工具不量測畫面更新率與畫格時間。評估遊戲效能時，請以 PresentMon 同時記錄。</li>\
<li>單次紀錄不足以支持因果結論，請依實驗計畫重複測試並使用比較功能。</li></ul>";

pub fn render(run: &Run) -> String {
    let segs = segments::build(run);
    let pooled = segments::pooled_by_label(run);
    let q = quality::assess(run);
    let title = format!("{} 記憶體監測報告", run.meta.game.title);
    let body = format!(
        "<header><h1>{}</h1><p class=\"sub\">QL-ColdRAM FC Research v{}，紀錄編號 {}</p></header>{}\
<section><h2>實驗概要</h2>{}</section>\
<section><h2>同場景前後比較</h2>{}</section>\
<section><h2>資料可信度</h2>{}</section>\
<section><h2>時間序列</h2><p class=\"note\">橫軸為經過時間，灰底為遊戲未執行。每個像素畫出該區間的最小值與最大值。資料缺漏處斷線。滑鼠移到圖上，或以 Tab 選取圖表後按左右方向鍵，可讀取各時間點的數值。</p>{}</section>\
<section><h2>各場景統計</h2>{}</section>\
<section><h2>指標明細</h2>{}</section>\
<section><h2>事件</h2>{}</section>\
<section><h2>判讀限制</h2>{LIMITS}</section>\
<footer><p>1 GiB = 1024³ 位元組，與工作管理員標示的 GB 相同。原始資料見同資料夾的 samples.csv 與 run.json。</p></footer>",
        esc(&title),
        esc(&run.meta.tool_version),
        esc(&run.meta.run_id),
        banners(&run.meta),
        facts(run, &pooled),
        same_scene_html(&segs),
        quality_html(&q),
        charts_html(&q),
        segment_table(&segs),
        metric_html(run, &q),
        events_html(run),
    );
    html::page(&title, &body, &payload(run, &q))
}

/// 供指標清單指令使用。
pub fn scope_order() -> [Scope; 4] {
    [Scope::Process, Scope::System, Scope::Disk, Scope::Check]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpretation_never_claims_coldness() {
        for a in [None, Some(0.0), Some(1e9)] {
            for b in [None, Some(0.0), Some(1e9)] {
                assert!(!interpret(a, b).contains("冷"));
            }
        }
        assert!(interpret(None, Some(1.0)).contains("無法比較"));
        assert!(interpret(Some(2e9), Some(2e9)).contains("都增加"));
    }

    #[test]
    fn charts_share_one_unit_each() {
        for c in CHARTS {
            let u = c.metrics[0].def().unit;
            assert!(c.metrics.iter().all(|m| m.def().unit == u), "{} 混用單位", c.title);
            assert!(c.metrics.len() <= 3);
        }
    }
}
