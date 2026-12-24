//! 依場景標記切段，並比較同一場景重複出現時的變化。
//!
//! 核心問題是「場景結束後記憶體是否仍維持高占用」。做法是比較同一場景
//! （例如比賽前與比賽後的主選單）尾段的中位數，避免拿不同場景互比。

use crate::metrics::{ALL, M};
use crate::model::{Phase, Sample};
use crate::run::Run;
use crate::stats::{self, Summary};
use serde::Serialize;
use serde_json::{json, Map, Value};

/// 尾段長度：取每段最後 30 秒，避開場景切換與載入。
pub const TAIL_MS: i64 = 30_000;
/// 尾段至少要有這麼多有效樣本才計算。
pub const TAIL_MIN_SAMPLES: usize = 10;

pub const UNMARKED: &str = "（未標記）";

#[derive(Clone, Debug)]
pub struct Segment {
    pub phase: Phase,
    pub label: String,
    /// 同一標籤第幾次出現，從 1 開始
    pub occurrence: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    pub samples: usize,
    pub stats: Vec<Option<Summary>>,
    pub tail_median: Vec<Option<f64>>,
}

impl Segment {
    pub fn duration_ms(&self) -> i64 {
        self.end_ms - self.start_ms
    }
    pub fn stat(&self, m: M) -> Option<&Summary> {
        self.stats[m as usize].as_ref()
    }
    pub fn tail(&self, m: M) -> Option<f64> {
        self.tail_median[m as usize]
    }
    pub fn name(&self) -> String {
        match self.phase {
            Phase::Game => self.label.clone(),
            p => p.label().to_string(),
        }
    }
    pub fn to_json(&self) -> Value {
        let mut metrics = Map::new();
        for m in ALL {
            let i = *m as usize;
            let mut v = match &self.stats[i] {
                Some(s) => serde_json::to_value(s).expect("可序列化"),
                None => json!({"n": 0, "status": "unavailable"}),
            };
            v["tail_median"] = match self.tail_median[i] {
                Some(t) => crate::model::json_number(t),
                None => crate::model::UNAVAILABLE.into(),
            };
            metrics.insert(m.def().id.into(), v);
        }
        json!({
            "phase": self.phase, "label": self.name(), "occurrence": self.occurrence,
            "start_ms": self.start_ms, "end_ms": self.end_ms, "samples": self.samples, "metrics": metrics,
        })
    }
}

fn summarize(phase: Phase, label: &str, occurrence: u32, s: &[&Sample]) -> Segment {
    let (start_ms, end_ms) = (s[0].t_ms, s[s.len() - 1].t_ms);
    let mut stats_v = Vec::new();
    let mut tail_v = Vec::new();
    for m in ALL {
        let all: Vec<f64> = s.iter().filter_map(|x| x.values.value(*m)).collect();
        let tail: Vec<f64> =
            s.iter().filter(|x| x.t_ms > end_ms - TAIL_MS).filter_map(|x| x.values.value(*m)).collect();
        stats_v.push(stats::summary(&all));
        tail_v.push(if tail.len() >= TAIL_MIN_SAMPLES { stats::median(&tail) } else { None });
    }
    Segment {
        phase,
        label: label.to_string(),
        occurrence,
        start_ms,
        end_ms,
        samples: s.len(),
        stats: stats_v,
        tail_median: tail_v,
    }
}

pub fn build(run: &Run) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut start = 0;
    let s = &run.samples;
    for i in 1..=s.len() {
        if i < s.len() && s[i].phase == s[start].phase && s[i].scene_index == s[start].scene_index {
            continue;
        }
        let part: Vec<&Sample> = s[start..i].iter().collect();
        let label = if s[start].scene_index == 0 { UNMARKED } else { s[start].scene.as_str() };
        let occ = 1 + out.iter().filter(|g| g.phase == s[start].phase && g.label == label).count() as u32;
        out.push(summarize(s[start].phase, label, occ, &part));
        start = i;
    }
    out
}

/// 把遊戲中的樣本依標籤合併，供跨實驗比較；第一項固定為整段遊戲。
pub fn pooled_by_label(run: &Run) -> Vec<Segment> {
    let game: Vec<&Sample> = run.samples.iter().filter(|s| s.phase == Phase::Game).collect();
    if game.is_empty() {
        return Vec::new();
    }
    let mut out = vec![summarize(Phase::Game, "（整段遊戲）", 1, &game)];
    let mut labels: Vec<&str> = Vec::new();
    for s in game.iter().filter(|s| s.scene_index > 0) {
        if !labels.contains(&s.scene.as_str()) {
            labels.push(&s.scene);
        }
    }
    for l in labels {
        let part: Vec<&Sample> = game.iter().copied().filter(|s| s.scene_index > 0 && s.scene == l).collect();
        out.push(summarize(Phase::Game, l, 1, &part));
    }
    out
}

pub const RETENTION_METRICS: &[M] =
    &[M::ProcWs, M::ProcPrivateWs, M::ProcPrivateBytes, M::ProcGpuDedicated, M::ProcGpuShared, M::SysAvailable];

#[derive(Clone, Debug, Serialize)]
pub struct SameScene {
    pub label: String,
    pub occurrence: u32,
    pub start_ms: i64,
    pub duration_ms: i64,
    pub values: Vec<SameSceneValue>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SameSceneValue {
    pub metric: &'static str,
    /// 尾段中位數；None 代表有效樣本不足
    pub tail_median: Option<f64>,
    /// 與第一次出現的差值；第一次本身為 None
    pub delta_from_first: Option<f64>,
}

/// 列出出現兩次以上的場景。
pub fn same_scene(segs: &[Segment]) -> Vec<SameScene> {
    let game: Vec<&Segment> = segs.iter().filter(|s| s.phase == Phase::Game && s.label != UNMARKED).collect();
    let mut out = Vec::new();
    for g in &game {
        if g.occurrence != 1 {
            continue;
        }
        let same: Vec<&&Segment> = game.iter().filter(|s| s.label == g.label).collect();
        if same.len() < 2 {
            continue;
        }
        for s in same {
            out.push(SameScene {
                label: s.label.clone(),
                occurrence: s.occurrence,
                start_ms: s.start_ms,
                duration_ms: s.duration_ms(),
                values: RETENTION_METRICS
                    .iter()
                    .map(|m| SameSceneValue {
                        metric: m.def().id,
                        tail_median: s.tail(*m),
                        delta_from_first: match (s.occurrence, s.tail(*m), g.tail(*m)) {
                            (1, _, _) => None,
                            (_, Some(a), Some(b)) => Some(a - b),
                            _ => None,
                        },
                    })
                    .collect(),
            });
        }
    }
    out
}
