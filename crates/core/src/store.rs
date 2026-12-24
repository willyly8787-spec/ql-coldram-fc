//! 逐筆寫入紀錄。每筆樣本立即寫出，程式或系統當掉時最多遺失最後一筆。
//!
//! - `meta.json`：實驗條件與環境
//! - `samples.csv`：每秒一列
//! - `events.jsonl`：場景標記、指標可用性變化、警告

use crate::csv;
use crate::metrics::{ALL, METRICS};
use crate::model::*;
use crate::timefmt;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

pub const META: &str = "meta.json";
pub const SAMPLES: &str = "samples.csv";
pub const EVENTS: &str = "events.jsonl";
pub const RUN_JSON: &str = "run.json";
pub const REPORT: &str = "report.html";

/// 指標以外的固定欄位。
pub const FIXED_COLUMNS: &[&str] =
    &["seq", "t_ms", "utc", "utc_ms", "phase", "scene_index", "scene", "dt_ms", "collect_us"];

pub fn header() -> String {
    csv::row(FIXED_COLUMNS.iter().copied().chain(METRICS.iter().map(|d| d.id)))
}

pub fn sample_row(s: &Sample) -> String {
    let mut f: Vec<String> = vec![
        s.seq.to_string(),
        s.t_ms.to_string(),
        timefmt::utc_iso(s.utc_ms),
        s.utc_ms.to_string(),
        s.phase.as_str().into(),
        s.scene_index.to_string(),
        s.scene.clone(),
        s.dt_ms.map_or_else(|| UNAVAILABLE.into(), fmt_number),
        s.collect_us.to_string(),
    ];
    f.extend(s.values.iter().map(|r| match r {
        Ok(v) => fmt_number(*v),
        Err(_) => UNAVAILABLE.into(),
    }));
    csv::row(f)
}

pub struct Recorder {
    dir: PathBuf,
    samples: BufWriter<File>,
    events: BufWriter<File>,
    /// 上一筆的可用性，用來只記錄「變化」
    prev: Vec<Option<Reason>>,
    first: bool,
}

impl Recorder {
    /// 建立新的紀錄資料夾；資料夾已存在時加上序號，絕不覆寫舊紀錄。
    pub fn create(out_dir: &Path, meta: &mut Meta) -> io::Result<Recorder> {
        fs::create_dir_all(out_dir)?;
        let base = meta.run_id.clone();
        let mut n = 1;
        let dir = loop {
            let d = out_dir.join(&meta.run_id);
            match fs::create_dir(&d) {
                Ok(()) => break d,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 1000 => {
                    n += 1;
                    meta.run_id = format!("{base}-{n}");
                }
                Err(e) => return Err(e),
            }
        };
        let mut samples = BufWriter::new(File::create(dir.join(SAMPLES))?);
        // BOM 讓繁體中文版 Excel 直接開啟時正確辨識 UTF-8
        samples.write_all("\u{feff}".as_bytes())?;
        samples.write_all(header().as_bytes())?;
        samples.flush()?;
        let events = BufWriter::new(File::create(dir.join(EVENTS))?);
        let mut r = Recorder { dir, samples, events, prev: vec![None; ALL.len()], first: true };
        r.write_meta(meta)?;
        Ok(r)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn write_meta(&mut self, meta: &Meta) -> io::Result<()> {
        let tmp = self.dir.join("meta.json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(meta)?)?;
        fs::rename(tmp, self.dir.join(META))
    }

    pub fn sample(&mut self, s: &Sample) -> io::Result<()> {
        for (i, r) in s.values.iter().enumerate() {
            let now = r.as_ref().err().cloned();
            if now != self.prev[i] || (self.first && now.is_some()) {
                let kind = EventKind::Availability {
                    metric: METRICS[i].id.into(),
                    seq: s.seq,
                    available: now.is_none(),
                    reason: now.clone(),
                };
                self.event(&Event { t_ms: s.t_ms, utc_ms: s.utc_ms, kind })?;
                self.prev[i] = now;
            }
        }
        self.first = false;
        self.samples.write_all(sample_row(s).as_bytes())?;
        self.samples.flush()
    }

    pub fn event(&mut self, e: &Event) -> io::Result<()> {
        serde_json::to_writer(&mut self.events, e)?;
        self.events.write_all(b"\n")?;
        self.events.flush()
    }
}
