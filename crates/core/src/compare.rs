//! 比較多份實驗紀錄。
//!
//! 只報告描述統計與重疊情形。樣本數少時不計算 p 值，避免給出沒有根據的顯著性。

use crate::csv;
use crate::html::{self, esc, Table};
use crate::metrics::{Unit, M};
use crate::model::*;
use crate::report;
use crate::run::Run;
use crate::segments::{self, Segment};
use crate::stats;
use crate::timefmt;
use serde::Serialize;
use serde_json::{json, Map, Value};

pub const COMPARED: &[M] = &[
    M::ProcWs,
    M::ProcPrivateWs,
    M::ProcPrivateBytes,
    M::ProcPageFaults,
    M::ProcHardFaults,
    M::ProcCpu,
    M::ProcGpuUtil,
    M::ProcGpuDedicated,
    M::ProcGpuShared,
    M::SysCommit,
    M::SysCommitLimit,
    M::SysAvailable,
    M::SysPageReads,
    M::SysCompression,
    M::SysPagefileUsed,
    M::DiskRead,
    M::DiskWrite,
    M::DiskReadLatency,
    M::DiskWriteLatency,
];

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub scene: String,
    pub metric: &'static str,
    /// median 或 p95
    pub stat: &'static str,
    /// 與輸入紀錄同順序；None 代表該紀錄沒有此場景或指標 unavailable
    pub values: Vec<Option<f64>>,
    /// 與第一份紀錄的差值
    pub delta: Vec<Option<f64>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Group {
    pub condition: String,
    pub runs: usize,
    /// 各次紀錄中位數的中位數、最小、最大
    pub median: f64,
    pub min: f64,
    pub max: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct GroupRow {
    pub scene: String,
    pub metric: &'static str,
    pub groups: Vec<Group>,
    /// 與第一組的範圍是否重疊；第一組為 None
    pub overlaps_first: Vec<Option<bool>>,
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub rows: Vec<Row>,
    pub groups: Vec<GroupRow>,
    pub warnings: Vec<String>,
}

fn distinct<T: PartialEq + Clone>(runs: &[Run], f: impl Fn(&Run) -> T) -> Vec<T> {
    let mut v: Vec<T> = Vec::new();
    for r in runs {
        let x = f(r);
        if !v.contains(&x) {
            v.push(x);
        }
    }
    v
}

fn env_warnings(runs: &[Run]) -> Vec<String> {
    let mut w = Vec::new();
    for r in runs {
        if r.meta.origin != Origin::Live {
            w.push(format!("{} 不是遊戲實測資料，比較結果不可用於研究結論。", r.meta.run_id));
        }
        if let Some(l) = &r.meta.host.compat_layer {
            w.push(format!("{} 在 {l} 上執行，不代表 Windows 的行為。", r.meta.run_id));
        }
    }
    let mut differ = |what: &str, n: usize| {
        if n > 1 {
            w.push(format!("各次紀錄的{what}不同，差異可能來自環境，而不是實驗條件。"));
        }
    };
    differ("遊戲", distinct(runs, |r| r.meta.game.title.clone()).len());
    differ("作業系統版本", distinct(runs, |r| r.meta.host.os.clone()).len());
    differ("處理器", distinct(runs, |r| r.meta.host.cpu.clone()).len());
    differ("顯示卡", distinct(runs, |r| r.meta.host.gpus.clone()).len());
    differ("實體記憶體容量", distinct(runs, |r| r.meta.host.total_physical_bytes).len());
    differ("監測工具版本", distinct(runs, |r| r.meta.tool_version.clone()).len());
    differ("硬錯誤追蹤（ETW）設定", distinct(runs, |r| r.meta.etw_enabled).len());
    let keys: Vec<String> = {
        let mut k: Vec<String> = runs.iter().flat_map(|r| r.meta.tags.keys().cloned()).collect();
        k.sort();
        k.dedup();
        k
    };
    for k in keys {
        differ(&format!("標籤「{k}」"), distinct(runs, |r| r.meta.tags.get(&k).cloned()).len());
    }
    w
}

pub fn compare(runs: &[Run]) -> Comparison {
    let pooled: Vec<Vec<Segment>> = runs.iter().map(segments::pooled_by_label).collect();
    let mut scenes: Vec<String> = Vec::new();
    for p in &pooled {
        for s in p {
            if !scenes.contains(&s.label) {
                scenes.push(s.label.clone());
            }
        }
    }
    let conditions = distinct(runs, |r| r.meta.condition.clone());
    let mut rows = Vec::new();
    let mut groups = Vec::new();
    for scene in &scenes {
        for m in COMPARED {
            let seg = |i: usize| pooled[i].iter().find(|s| &s.label == scene).and_then(|s| s.stat(*m));
            for (stat, f) in [("median", (|s| s.median) as fn(&stats::Summary) -> f64), ("p95", |s| s.p95)] {
                let values: Vec<Option<f64>> = (0..runs.len()).map(|i| seg(i).map(f)).collect();
                if values.iter().all(Option::is_none) {
                    continue;
                }
                let delta = values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| if i == 0 { None } else { Some((*v)? - values[0]?) })
                    .collect();
                rows.push(Row { scene: scene.clone(), metric: m.def().id, stat, values, delta });
            }
            if conditions.len() > 1 {
                let mut gs = Vec::new();
                for c in &conditions {
                    let v: Vec<f64> = (0..runs.len())
                        .filter(|i| &runs[*i].meta.condition == c)
                        .filter_map(|i| seg(i).map(|s| s.median))
                        .collect();
                    if let Some(s) = stats::summary(&v) {
                        gs.push(Group { condition: c.clone(), runs: s.n, median: s.median, min: s.min, max: s.max });
                    }
                }
                if gs.len() > 1 {
                    let overlaps_first = gs
                        .iter()
                        .enumerate()
                        .map(|(i, g)| (i > 0).then(|| g.min <= gs[0].max && gs[0].min <= g.max))
                        .collect();
                    groups.push(GroupRow { scene: scene.clone(), metric: m.def().id, groups: gs, overlaps_first });
                }
            }
        }
    }
    let mut warnings = env_warnings(runs);
    if conditions.len() > 1 {
        for c in &conditions {
            let n = runs.iter().filter(|r| &r.meta.condition == c).count();
            if n < 3 {
                let name = if c.is_empty() { "（未填）" } else { c };
                warnings
                    .push(format!("條件「{name}」只有 {n} 份紀錄，少於 3 份，無法判斷差異是否大於重複測試的變動。"));
            }
        }
    }
    Comparison { rows, groups, warnings }
}

pub fn to_csv(runs: &[Run], c: &Comparison) -> String {
    let mut heads: Vec<String> = ["scene", "metric", "stat"].map(String::from).to_vec();
    heads.extend(runs.iter().map(|r| r.meta.run_id.clone()));
    heads.extend(runs.iter().skip(1).map(|r| format!("delta:{}", r.meta.run_id)));
    let mut o = String::from("\u{feff}");
    o.push_str(&csv::row(&heads));
    let mut cond: Vec<String> = ["", "condition", ""].map(String::from).to_vec();
    cond.extend(runs.iter().map(|r| r.meta.condition.clone()));
    cond.resize(heads.len(), String::new());
    o.push_str(&csv::row(&cond));
    for r in &c.rows {
        let mut f = vec![r.scene.clone(), r.metric.into(), r.stat.into()];
        let t = |v: &Option<f64>| v.map_or_else(|| UNAVAILABLE.into(), fmt_number);
        f.extend(r.values.iter().map(t));
        f.extend(r.delta.iter().skip(1).map(t));
        o.push_str(&csv::row(&f));
    }
    o
}

pub fn to_json(runs: &[Run], c: &Comparison) -> Value {
    json!({
        "schema_version": crate::SCHEMA_VERSION,
        "tool_version": crate::TOOL_VERSION,
        "runs": runs.iter().map(|r| &r.meta).collect::<Vec<_>>(),
        "comparison": c,
        "null_means": UNAVAILABLE,
    })
}

const CHART_RUNS: usize = 8;

fn payload(runs: &[Run]) -> Value {
    let mut data = Map::new();
    let shown = &runs[..runs.len().min(CHART_RUNS)];
    let game = |r: &Run| r.samples.iter().filter(|s| s.phase == Phase::Game).cloned().collect::<Vec<_>>();
    let cut: Vec<Run> = shown.iter().map(|r| Run { samples: game(r), ..r.clone() }).collect();
    let times: Vec<Vec<i64>> = cut
        .iter()
        .map(|r| {
            let t0 = r.samples.first().map_or(0, |s| s.t_ms);
            r.samples.iter().map(|s| s.t_ms - t0).collect()
        })
        .collect();
    let mut charts = Vec::new();
    for (title, unit, m) in CHARTS {
        let mut series = Vec::new();
        for (i, r) in cut.iter().enumerate() {
            let v = report::chart_values(r, *m);
            if v.iter().all(Value::is_null) {
                continue;
            }
            let key = format!("{i}:{}", m.def().id);
            data.insert(key.clone(), v.into());
            series.push(json!({"name": name(&r.meta), "key": key, "t": i, "slot": i + 1}));
        }
        charts.push(json!({"title": title, "unit": unit, "series": series, "legend": true}));
    }
    json!({"times": times, "data": data, "charts": charts, "scenes": [], "gap": 2500})
}

const CHARTS: &[(&str, &str, M)] = &[
    ("Working Set", "GiB", M::ProcWs),
    ("Private Bytes", "GiB", M::ProcPrivateBytes),
    ("可用實體記憶體", "GiB", M::SysAvailable),
];

fn name(m: &Meta) -> String {
    if m.condition.is_empty() {
        m.run_id.clone()
    } else {
        format!("{}（{}）", m.condition, m.run_id)
    }
}

pub fn render(runs: &[Run], c: &Comparison) -> String {
    let p = payload(runs);
    let mut b = String::from("<header><h1>實驗紀錄比較</h1>");
    b.push_str(&format!(
        "<p class=\"sub\">QL-ColdRAM FC Research v{}，共 {} 份紀錄</p></header>",
        crate::TOOL_VERSION,
        runs.len()
    ));
    if runs.iter().any(|r| r.meta.origin == Origin::Synthetic) {
        b.push_str("<p class=\"banner\" role=\"alert\">包含合成測試資料，不是實測結果，不可引用。</p>");
    } else if runs.iter().any(|r| r.meta.origin == Origin::Selftest || r.meta.host.compat_layer.is_some()) {
        b.push_str("<p class=\"banner\" role=\"alert\">包含自我測試或相容層上的紀錄，不可用於研究結論。</p>");
    }

    b.push_str("<section><h2>比較對象</h2>");
    let mut t = Table::new(
        "第一份紀錄為基準",
        &["紀錄", "條件", "遊戲", "開始時間", "長度", "實體記憶體", "作業系統"].map(String::from),
        9,
    );
    for r in runs {
        let m = &r.meta;
        t.row(
            &[
                esc(&m.run_id),
                if m.condition.is_empty() { "（未填）".into() } else { esc(&m.condition) },
                esc(&m.game.title),
                timefmt::local(m.start_utc_ms, m.utc_offset_min),
                timefmt::duration(r.duration_ms()),
                html::opt(m.host.total_physical_bytes.map(|v| v as f64), Unit::Bytes),
                esc(&m.host.os),
            ],
            9,
        );
    }
    b.push_str(&t.done());
    b.push_str("</section><section><h2>比較前須知</h2><ul>");
    for w in &c.warnings {
        b.push_str(&format!("<li>{}</li>", esc(w)));
    }
    b.push_str("<li>差值只描述這幾份紀錄，不是統計顯著性。</li></ul></section>");

    b.push_str("<section><h2>時間序列</h2><p class=\"note\">橫軸自偵測到遊戲起算，只畫遊戲執行期間。</p>");
    if runs.len() > CHART_RUNS {
        b.push_str(&format!("<p class=\"note\">圖表只畫前 {CHART_RUNS} 份紀錄，其餘請看下方表格。</p>"));
    }
    for (i, (title, unit, _)) in CHARTS.iter().enumerate() {
        b.push_str(&format!("<figure><figcaption>{}<span class=\"unit\">{unit}</span></figcaption>", esc(title)));
        if p["charts"][i]["series"].as_array().is_some_and(|s| !s.is_empty()) {
            b.push_str(&format!("<div class=\"chart\" data-chart=\"{i}\"></div>"));
        } else {
            b.push_str("<p class=\"missing\">unavailable</p>");
        }
        b.push_str("</figure>");
    }
    b.push_str("</section>");

    if !c.groups.is_empty() {
        b.push_str("<section><h2>依實驗條件彙總</h2><p class=\"note\">先取每份紀錄的中位數，再取同條件各次的中位數與範圍。範圍重疊時，不應宣稱兩個條件有差異。</p>");
        let mut scene = "";
        let mut table: Option<Table> = None;
        for g in &c.groups {
            if g.scene != scene {
                if let Some(t) = table.take() {
                    b.push_str(&t.done());
                }
                scene = &g.scene;
                table = Some(Table::new(
                    scene,
                    &["指標", "條件", "紀錄數", "中位數", "範圍", "與第一組相比"].map(String::from),
                    9,
                ));
            }
            let m = M::from_id(g.metric).expect("已知指標").def();
            for (i, x) in g.groups.iter().enumerate() {
                let versus = match g.overlaps_first[i] {
                    None => "基準".to_string(),
                    Some(true) => format!("{}，範圍重疊", html::signed(x.median - g.groups[0].median, m.unit)),
                    Some(false) => format!("{}，範圍不重疊", html::signed(x.median - g.groups[0].median, m.unit)),
                };
                table.as_mut().expect("已建立").row(
                    &[
                        esc(m.name),
                        if x.condition.is_empty() { "（未填）".into() } else { esc(&x.condition) },
                        x.runs.to_string(),
                        html::value(x.median, m.unit),
                        format!("{} 至 {}", html::value(x.min, m.unit), html::value(x.max, m.unit)),
                        versus,
                    ],
                    9,
                );
            }
        }
        if let Some(t) = table {
            b.push_str(&t.done());
        }
        b.push_str("</section>");
    }

    b.push_str("<section><h2>逐份紀錄比較</h2><p class=\"note\">數值為中位數，括號內為與基準的差值。95 百分位請見 compare.csv。</p>");
    let mut heads = vec!["指標".to_string()];
    heads.extend(runs.iter().map(|r| name(&r.meta)));
    let mut i = 0;
    while i < c.rows.len() {
        let scene = &c.rows[i].scene;
        let mut t = Table::new(scene, &heads, 1);
        while i < c.rows.len() && &c.rows[i].scene == scene {
            let r = &c.rows[i];
            i += 1;
            if r.stat != "median" {
                continue;
            }
            let m = M::from_id(r.metric).expect("已知指標").def();
            let mut cells = vec![esc(m.name)];
            for (v, d) in r.values.iter().zip(&r.delta) {
                let mut s = html::opt(*v, m.unit);
                if let Some(d) = d {
                    s.push_str(&format!("<br><span class=\"delta\">({})</span>", html::signed(*d, m.unit)));
                }
                cells.push(s);
            }
            t.row(&cells, 1);
        }
        b.push_str(&t.done());
    }
    b.push_str("</section><footer><p>1 GiB = 1024³ 位元組，與工作管理員標示的 GB 相同。</p></footer>");
    html::page("實驗紀錄比較", &b, &p)
}
