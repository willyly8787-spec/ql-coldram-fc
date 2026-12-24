//! 讀回紀錄，以及輸出 run.json 與 report.html。
//!
//! 即時監測結束時與事後 `report` 指令走同一條路徑：
//! 一律由已寫入磁碟的 CSV 重新計算，因此報告必定能由原始檔重現。

use crate::csv;
use crate::metrics::{COUNT, METRICS};
use crate::model::*;
use crate::store;
use crate::{quality, report, segments};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Run {
    pub meta: Meta,
    pub samples: Vec<Sample>,
    pub events: Vec<Event>,
    /// 讀檔時發現的問題
    pub load_warnings: Vec<String>,
}

fn read(dir: &Path, name: &str) -> Result<String, String> {
    let p = dir.join(name);
    let bytes = fs::read(&p).map_err(|e| format!("無法讀取 {}：{e}", p.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

impl Run {
    pub fn load(dir: &Path) -> Result<Run, String> {
        let meta: Meta =
            serde_json::from_str(&read(dir, store::META)?).map_err(|e| format!("meta.json 格式錯誤：{e}"))?;
        if meta.schema_version > crate::SCHEMA_VERSION {
            return Err(format!("紀錄格式版本 {} 比本程式新，請更新工具", meta.schema_version));
        }
        let mut warnings = Vec::new();
        let events = parse_events(&read(dir, store::EVENTS)?, &mut warnings);
        let samples = parse_samples(&read(dir, store::SAMPLES)?, &events, &mut warnings)?;
        if samples.is_empty() {
            return Err("這份紀錄沒有任何樣本".into());
        }
        Ok(Run { meta, samples, events, load_warnings: warnings })
    }

    pub fn duration_ms(&self) -> i64 {
        match (self.samples.first(), self.samples.last()) {
            (Some(a), Some(b)) => b.t_ms - a.t_ms,
            _ => 0,
        }
    }
}

fn parse_events(text: &str, warnings: &mut Vec<String>) -> Vec<Event> {
    let mut out = Vec::new();
    let mut bad = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str::<Event>(line) {
            Ok(e) => out.push(e),
            Err(_) => bad += 1,
        }
    }
    if bad > 0 {
        warnings.push(format!("events.jsonl 有 {bad} 列無法解析，已略過"));
    }
    out
}

fn parse_samples(text: &str, events: &[Event], warnings: &mut Vec<String>) -> Result<Vec<Sample>, String> {
    let (mut rows, truncated) = csv::parse(text);
    if truncated {
        rows.pop();
        warnings.push("samples.csv 最後一列不完整（可能是異常中斷），已捨棄該列".into());
    }
    let mut it = rows.into_iter();
    let head = it.next().ok_or("samples.csv 是空的")?;
    let col = |name: &str| head.iter().position(|h| h == name).ok_or(format!("samples.csv 缺少欄位 {name}"));
    let fixed: Vec<usize> = store::FIXED_COLUMNS.iter().map(|c| col(c)).collect::<Result<_, _>>()?;
    // 舊版紀錄可能沒有新指標；缺少的欄位視為 unavailable。
    let metric_cols: Vec<Option<usize>> = METRICS.iter().map(|d| head.iter().position(|h| h == d.id)).collect();

    // 每個指標的不可用原因，依 seq 排列
    let mut reasons: Vec<Vec<(u64, Option<Reason>)>> = vec![Vec::new(); COUNT];
    for e in events {
        if let EventKind::Availability { metric, seq, reason, .. } = &e.kind {
            if let Some(i) = METRICS.iter().position(|d| d.id == metric) {
                reasons[i].push((*seq, reason.clone()));
            }
        }
    }
    let mut cursor = vec![0usize; COUNT];

    let mut out = Vec::new();
    for (n, r) in it.enumerate() {
        let bad = |c: &str| format!("samples.csv 第 {} 列的 {c} 無法解析", n + 2);
        if r.len() != head.len() {
            return Err(format!("samples.csv 第 {} 列欄位數不符", n + 2));
        }
        let get = |i: usize| r[fixed[i]].as_str();
        let seq: u64 = get(0).parse().map_err(|_| bad("seq"))?;
        let mut vals = Vec::with_capacity(COUNT);
        for (i, c) in metric_cols.iter().enumerate() {
            while cursor[i] < reasons[i].len() && reasons[i][cursor[i]].0 <= seq {
                cursor[i] += 1;
            }
            let why = cursor[i].checked_sub(1).and_then(|k| reasons[i][k].1.clone());
            vals.push(match c {
                None => Err(Reason::new(Code::Unknown, "這份紀錄沒有此欄位")),
                Some(c) if r[*c] == UNAVAILABLE => Err(why.unwrap_or(Code::Unknown.into())),
                Some(c) => {
                    let v: f64 = r[*c].parse().map_err(|_| bad(METRICS[i].id))?;
                    if !v.is_finite() {
                        return Err(bad(METRICS[i].id));
                    }
                    Ok(v)
                }
            });
        }
        out.push(Sample {
            seq,
            t_ms: get(1).parse().map_err(|_| bad("t_ms"))?,
            utc_ms: get(3).parse().map_err(|_| bad("utc_ms"))?,
            phase: Phase::parse(get(4)).ok_or_else(|| bad("phase"))?,
            scene_index: get(5).parse().map_err(|_| bad("scene_index"))?,
            scene: get(6).to_string(),
            dt_ms: match get(7) {
                UNAVAILABLE => None,
                s => Some(s.parse().map_err(|_| bad("dt_ms"))?),
            },
            collect_us: get(8).parse().map_err(|_| bad("collect_us"))?,
            values: Readings::from_vec(vals),
        });
    }
    if out.windows(2).any(|w| w[1].t_ms <= w[0].t_ms || w[1].seq <= w[0].seq) {
        return Err("samples.csv 的時間或序號沒有遞增，檔案可能被改動過".into());
    }
    Ok(out)
}

/// 完整的機器可讀輸出。取不到的值寫成字串 "unavailable"，原因列在 `unavailable` 區段。
pub fn to_json(run: &Run) -> Value {
    let mut series = Map::new();
    for (i, d) in METRICS.iter().enumerate() {
        let mut spans: Vec<Value> = Vec::new();
        let mut open: Option<(u64, u64, Reason)> = None;
        let mut values = Vec::with_capacity(run.samples.len());
        for s in &run.samples {
            match s.values.iter().nth(i).expect("固定長度") {
                Ok(v) => {
                    values.push(json_number(*v));
                    if let Some((a, b, r)) = open.take() {
                        spans.push(json!({"from_seq": a, "to_seq": b, "reason": r, "text": r.to_string()}));
                    }
                }
                Err(e) => {
                    values.push(UNAVAILABLE.into());
                    open = match open.take() {
                        Some((a, _, r)) if r == *e => Some((a, s.seq, r)),
                        Some((a, b, r)) => {
                            spans.push(json!({"from_seq": a, "to_seq": b, "reason": r, "text": r.to_string()}));
                            Some((s.seq, s.seq, e.clone()))
                        }
                        None => Some((s.seq, s.seq, e.clone())),
                    };
                }
            }
        }
        if let Some((a, b, r)) = open {
            spans.push(json!({"from_seq": a, "to_seq": b, "reason": r, "text": r.to_string()}));
        }
        let mut o = serde_json::to_value(d).expect("可序列化");
        o["values"] = values.into();
        o["unavailable"] = spans.into();
        series.insert(d.id.into(), o);
    }
    let segs = segments::build(run);
    json!({
        "schema_version": crate::SCHEMA_VERSION,
        "meta": run.meta,
        "time": {
            "seq": run.samples.iter().map(|s| s.seq).collect::<Vec<_>>(),
            "t_ms": run.samples.iter().map(|s| s.t_ms).collect::<Vec<_>>(),
            "utc_ms": run.samples.iter().map(|s| s.utc_ms).collect::<Vec<_>>(),
            "phase": run.samples.iter().map(|s| s.phase).collect::<Vec<_>>(),
            "scene_index": run.samples.iter().map(|s| s.scene_index).collect::<Vec<_>>(),
        },
        "series": series,
        "segments": segs.iter().map(segments::Segment::to_json).collect::<Vec<_>>(),
        "same_scene_comparison": segments::same_scene(&segs),
        "quality": quality::assess(run),
        "events": run.events,
    })
}

/// 由原始檔重新產生 run.json 與 report.html。
pub fn finalize(dir: &Path) -> Result<Run, String> {
    let run = Run::load(dir)?;
    let w = |name: &str, data: String| {
        let p = dir.join(name);
        fs::write(&p, data).map_err(|e| format!("無法寫入 {}：{e}", p.display()))
    };
    w(store::RUN_JSON, serde_json::to_string(&to_json(&run)).map_err(|e| e.to_string())?)?;
    w(store::REPORT, report::render(&run))?;
    Ok(run)
}
