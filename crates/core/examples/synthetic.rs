//! 產生合成測試資料，用來檢查報告版面與分析邏輯。
//!
//! 數值由公式產生，不是任何實測結果；紀錄會標為 synthetic，報告頂端固定顯示警示。
//! 用法：cargo run -p ql-coldram-core --example synthetic -- <輸出資料夾>

use ql_coldram_core::html::{GIB, MIB};
use ql_coldram_core::metrics::M;
use ql_coldram_core::model::*;
use ql_coldram_core::store::Recorder;
use ql_coldram_core::{run, SCHEMA_VERSION, TOOL_VERSION};
use std::path::{Path, PathBuf};

/// 場景名稱、秒數、Working Set 目標、Private Bytes 目標（GiB）
pub type Script = &'static [(&'static str, u32, f64, f64)];

/// 比賽後主選單比比賽前多留 2 GiB 駐留量與 1.5 GiB 認可量。
pub const RETAINED: Script =
    &[("主選單", 120, 6.0, 6.5), ("載入中", 30, 7.0, 7.5), ("比賽中", 300, 8.0, 8.5), ("主選單", 120, 8.0, 8.0)];

pub fn meta(run_id: &str, condition: &str) -> Meta {
    Meta {
        schema_version: SCHEMA_VERSION,
        tool_version: TOOL_VERSION.into(),
        run_id: run_id.into(),
        origin: Origin::Synthetic,
        start_utc_ms: 1_798_081_445_000,
        utc_offset_min: 480,
        interval_ms: 1000,
        condition: condition.into(),
        note: "由 examples/synthetic.rs 產生".into(),
        tags: Default::default(),
        game: GameInfo {
            title: "FC26".into(),
            exe: "FC26.exe".into(),
            pid: 4242,
            disk_number: Some(1),
            disk_is_ssd: Some(true),
            handle_access: "query_limited".into(),
        },
        host: Host {
            os: "合成環境".into(),
            os_build: Some(26100),
            os_server: Some(false),
            logical_cpus: Some(16),
            total_physical_bytes: Some(16 * GIB as u64),
            ..Default::default()
        },
        etw_enabled: false,
    }
}

/// 固定種子的擬亂數，讓每次輸出完全相同。
struct Rng(u64);
impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

pub fn write(out: &Path, mut m: Meta, script: Script, seed: u64) -> PathBuf {
    let mut rec = Recorder::create(out, &mut m).expect("建立資料夾");
    let mut rng = Rng(seed | 1);
    let (mut seq, mut t, mut ws, mut pb) = (0u64, 0i64, 1.0, 1.2);
    let mut push = |rec: &mut Recorder, phase, idx: u32, scene: &str, v: Readings| {
        let s = Sample {
            seq,
            t_ms: t,
            utc_ms: m.start_utc_ms + t,
            phase,
            scene_index: idx,
            scene: scene.into(),
            dt_ms: (seq > 0).then_some(1000.0),
            collect_us: 9000,
            values: v,
        };
        rec.sample(&s).expect("寫入");
        seq += 1;
        t += 1000;
        t
    };
    let system = |avail: f64| {
        let mut r = Readings::all_unavailable(Code::ProcessNotRunning.into());
        r.set(M::SysAvailable, Ok((avail * GIB).round()));
        r.set(M::SysStandby, Ok((avail * 0.6 * GIB).round()));
        r.set(M::SysModified, Ok(200.0 * MIB));
        r.set(M::SysCommit, Ok(((20.0 - avail) * GIB).round()));
        r.set(M::SysCommitLimit, Ok(24.0 * GIB));
        r.set(M::SysPagefileUsed, Ok(300.0 * MIB));
        r.set(
            M::SysCompression,
            Err(Reason::new(Code::InstanceNotFound, "沒有 Memory Compression 行程，可能未啟用記憶體壓縮")),
        );
        r.set(M::SysPageReads, Ok(3.0));
        r.set(M::SysCpu, Ok(8.0));
        r
    };
    let mut now = 0;
    for _ in 0..10 {
        now = push(&mut rec, Phase::Pre, 0, "", system(11.0));
    }
    let ev = |t_ms: i64, kind| Event { t_ms, utc_ms: 1_798_081_445_000 + t_ms, kind };
    rec.event(&ev(now, EventKind::ProcessStart { exe: "FC26.exe".into(), pid: 4242 })).expect("寫入");
    let mut fresh = true;
    for (i, (label, secs, want_ws, want_pb)) in script.iter().enumerate() {
        let idx = i as u32 + 1;
        rec.event(&ev(now, EventKind::Scene { index: idx, label: (*label).into(), via: "合成".into() })).expect("寫入");
        let busy = *label == "比賽中";
        for k in 0..*secs {
            // 前 20 秒線性接近目標，之後固定，方便測試核對
            let step = f64::from(20u32.saturating_sub(k).max(1));
            ws += (want_ws - ws) / step;
            pb += (want_pb - pb) / step;
            let mut r = system(11.0 - ws);
            r.set(M::ProcWs, Ok((ws * GIB).round()));
            r.set(M::ProcPrivateWs, Ok(((ws - 0.4) * GIB).round()));
            r.set(M::ProcPrivateBytes, Ok((pb * GIB).round()));
            r.set(M::ChkPdhWs, Ok((ws * GIB * 1.001).round()));
            r.set(M::ChkPdhPrivateBytes, Ok((pb * GIB * 1.001).round()));
            let rate = |v: f64| if fresh { Err(Code::WarmingUp.into()) } else { Ok(v) };
            r.set(M::ProcPageFaults, rate(500.0 + 3000.0 * rng.unit() * if k < 20 { 8.0 } else { 1.0 }));
            r.set(M::ProcCpu, rate(if busy { 38.0 } else { 12.0 } + 6.0 * rng.unit()));
            r.set(M::SysCpu, Ok(if busy { 48.0 } else { 20.0 } + 6.0 * rng.unit()));
            r.set(M::ProcGpuUtil, Ok(if busy { 85.0 } else { 45.0 } + 10.0 * rng.unit()));
            r.set(M::SysGpuUtil, Ok(if busy { 88.0 } else { 48.0 } + 8.0 * rng.unit()));
            r.set(M::ProcGpuDedicated, Ok(if busy { 5.2 } else { 4.6 } * GIB));
            r.set(M::ProcGpuShared, Ok(0.3 * GIB));
            r.set(M::SysGpuDedicated, Ok(if busy { 5.9 } else { 5.3 } * GIB));
            r.set(M::ProcHardFaults, Err(Reason::new(Code::NotEnabled, "未加上 --etw")));
            let io = k < 20 || rng.unit() > 0.6;
            r.set(M::DiskRead, Ok(if io { 180.0 * MIB * rng.unit() } else { 0.0 }));
            r.set(M::DiskWrite, Ok(2.0 * MIB * rng.unit()));
            r.set(M::DiskReadLatency, if io { Ok(0.1 + 0.5 * rng.unit()) } else { Err(Code::NoIoInInterval.into()) });
            r.set(M::DiskWriteLatency, Ok(0.05 + 0.1 * rng.unit()));
            now = push(&mut rec, Phase::Game, idx, label, r);
            fresh = false;
        }
    }
    let (idx, last) = (script.len() as u32, script[script.len() - 1].0);
    rec.event(&ev(now, EventKind::ProcessExit { exe: "FC26.exe".into(), pid: 4242 })).expect("寫入");
    for _ in 0..30 {
        push(&mut rec, Phase::Post, idx, last, system(11.2));
    }
    rec.dir().to_path_buf()
}

#[allow(dead_code)]
fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("請指定輸出資料夾"));
    // 三份紀錄刻意略有不同，讓比較報告的線條與差值看得出來
    const A2: Script =
        &[("主選單", 120, 6.2, 6.7), ("載入中", 30, 7.1, 7.6), ("比賽中", 300, 8.2, 8.7), ("主選單", 120, 8.1, 8.2)];
    const B1: Script =
        &[("主選單", 120, 5.0, 5.6), ("載入中", 30, 5.8, 6.4), ("比賽中", 300, 6.6, 7.2), ("主選單", 120, 5.4, 6.0)];
    let runs = [
        ("synthetic-A1", "合成條件 A", RETAINED, 1),
        ("synthetic-A2", "合成條件 A", A2, 2),
        ("synthetic-B1", "合成條件 B", B1, 3),
    ];
    for (id, cond, script, seed) in runs {
        let dir = write(&out, meta(id, cond), script, seed);
        run::finalize(&dir).expect("產生報告");
        println!("{}", dir.display());
    }
}
