//! 一次紀錄的寫入狀態：序號、經過時間、目前場景。即時監測與自我測試共用。

use crate::win::Collected;
use ql_coldram_core::metrics::M;
use ql_coldram_core::model::*;
use ql_coldram_core::run::{self, Run};
use ql_coldram_core::store::Recorder;
use ql_coldram_core::timefmt;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub struct Session {
    rec: Recorder,
    t0: Instant,
    seq: u64,
    prev: Option<Instant>,
    scene_index: u32,
    scene: String,
}

fn io(e: std::io::Error) -> String {
    format!("無法寫入紀錄：{e}")
}

impl Session {
    pub fn create(out: &Path, mut meta: Meta, t0: Instant) -> Result<Session, String> {
        let rec = Recorder::create(out, &mut meta).map_err(io)?;
        Ok(Session { rec, t0, seq: 0, prev: None, scene_index: 0, scene: String::new() })
    }

    pub fn dir(&self) -> PathBuf {
        self.rec.dir().to_path_buf()
    }

    fn t_ms(&self, at: Instant) -> i64 {
        at.saturating_duration_since(self.t0).as_millis() as i64
    }

    pub fn event(&mut self, at: Instant, kind: EventKind) -> Result<(), String> {
        // 事件的 UTC 由經過時間回推，避免補寫事件時使用錯誤的現在時刻
        let utc_ms = timefmt::now_utc_ms() - at.elapsed().as_millis() as i64;
        self.rec.event(&Event { t_ms: self.t_ms(at), utc_ms, kind }).map_err(io)
    }

    pub fn mark(&mut self, at: Instant, label: &str, via: &str) -> Result<(), String> {
        self.scene_index += 1;
        self.scene = label.to_string();
        self.event(at, EventKind::Scene { index: self.scene_index, label: label.into(), via: via.into() })
    }

    pub fn push(&mut self, c: &Collected, phase: Phase) -> Result<(), String> {
        for w in &c.warnings {
            self.event(c.at, EventKind::Warning { message: w.clone() })?;
        }
        let dt_ms = self.prev.replace(c.at).map(|p| c.at.duration_since(p).as_secs_f64() * 1000.0);
        let s = Sample {
            seq: self.seq,
            t_ms: self.t_ms(c.at),
            utc_ms: c.utc_ms,
            phase,
            scene_index: self.scene_index,
            scene: self.scene.clone(),
            dt_ms,
            collect_us: c.cost_us,
            values: c.readings.clone(),
        };
        self.seq += 1;
        self.rec.sample(&s).map_err(io)
    }

    pub fn status(&self, c: &Collected) -> String {
        let g = |m: M| c.readings.value(m).map_or("unavailable".into(), ql_coldram_core::html::bytes);
        format!(
            "{}  {}  WS {}  Private Bytes {}  系統可用 {}",
            timefmt::duration(self.t_ms(c.at)),
            if self.scene.is_empty() { "（未標記）" } else { &self.scene },
            g(M::ProcWs),
            g(M::ProcPrivateBytes),
            g(M::SysAvailable)
        )
    }

    /// 結束寫入並產生報告。
    pub fn finish(self) -> Result<(PathBuf, Run), String> {
        let dir = self.dir();
        drop(self.rec);
        let run = run::finalize(&dir)?;
        Ok((dir, run))
    }
}
