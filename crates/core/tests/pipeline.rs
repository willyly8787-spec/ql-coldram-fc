//! 寫入 → 讀回 → 分析 → 報告的完整流程測試。全部使用合成資料。

#[path = "../examples/synthetic.rs"]
mod synthetic;

use ql_coldram_core::html::GIB;
use ql_coldram_core::metrics::M;
use ql_coldram_core::model::*;
use ql_coldram_core::quality::{self, Status};
use ql_coldram_core::run::{self, Run};
use ql_coldram_core::{compare, report, segments, store};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use synthetic::{meta, write, RETAINED};

struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Tmp {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!(
            "ql-coldram-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sample_run(t: &Tmp) -> (PathBuf, Run) {
    let d = write(&t.0, meta("r", "A"), RETAINED, 7);
    let r = Run::load(&d).unwrap();
    (d, r)
}

#[test]
fn round_trip_preserves_values_and_reasons() {
    let t = Tmp::new();
    let (_, r) = sample_run(&t);
    assert_eq!(r.samples.len(), 10 + 570 + 30);
    assert!(r.load_warnings.is_empty());
    let last_game = r.samples.iter().rfind(|s| s.phase == Phase::Game).unwrap();
    assert_eq!(last_game.values.value(M::ProcWs), Some(8.0 * GIB));
    // 取不到的原因由 events.jsonl 還原
    assert_eq!(last_game.values.get(M::ProcHardFaults).as_ref().unwrap_err().code, Code::NotEnabled);
    let first_game = r.samples.iter().find(|s| s.phase == Phase::Game).unwrap();
    assert_eq!(first_game.values.get(M::ProcCpu).as_ref().unwrap_err().code, Code::WarmingUp);
    assert_eq!(r.samples[0].values.get(M::ProcWs).as_ref().unwrap_err().code, Code::ProcessNotRunning);
    // 每一筆取不到的值都有原因
    assert!(r.samples.iter().flat_map(|s| s.values.iter()).all(|v| !matches!(v, Err(e) if e.code == Code::Unknown)));
}

#[test]
fn unavailable_is_spelled_out_everywhere() {
    let t = Tmp::new();
    let (d, r) = sample_run(&t);
    run::finalize(&d).unwrap();
    let csv = fs::read_to_string(d.join(store::SAMPLES)).unwrap();
    assert!(csv.lines().skip(1).all(|l| l.contains(UNAVAILABLE)));
    let j: serde_json::Value = serde_json::from_str(&fs::read_to_string(d.join(store::RUN_JSON)).unwrap()).unwrap();
    let s = &j["series"]["proc_hard_faults_per_s"];
    assert_eq!(s["values"].as_array().unwrap().len(), r.samples.len());
    assert!(s["values"].as_array().unwrap().iter().all(|v| v == UNAVAILABLE));
    // 遊戲前、遊戲中、遊戲後三段原因不同，必須分開列出
    assert_eq!(s["unavailable"].as_array().unwrap().len(), 3);
    assert_eq!(s["unavailable"][1]["reason"]["code"], "not_enabled");
    for (_, v) in j["series"].as_object().unwrap() {
        assert!(v["values"].as_array().unwrap().iter().all(|x| x.is_number() || x == UNAVAILABLE));
    }
}

#[test]
fn same_scene_comparison_matches_known_answer() {
    let t = Tmp::new();
    let (_, r) = sample_run(&t);
    let c = segments::same_scene(&segments::build(&r));
    assert_eq!(c.len(), 2);
    assert_eq!((c[1].label.as_str(), c[1].occurrence), ("主選單", 2));
    let v = |m: M| c[1].values.iter().find(|v| v.metric == m.def().id).unwrap().delta_from_first.unwrap();
    assert!((v(M::ProcWs) - 2.0 * GIB).abs() < 1.0);
    assert!((v(M::ProcPrivateBytes) - 1.5 * GIB).abs() < 1.0);
    assert!(c[0].values.iter().all(|v| v.delta_from_first.is_none()));
}

#[test]
fn short_segment_reports_insufficient_instead_of_guessing() {
    let t = Tmp::new();
    let d =
        write(&t.0, meta("r", ""), &[("主選單", 5, 6.0, 6.0), ("比賽中", 40, 8.0, 8.0), ("主選單", 5, 6.0, 6.0)], 1);
    let c = segments::same_scene(&segments::build(&Run::load(&d).unwrap()));
    assert!(c.iter().flat_map(|s| &s.values).all(|v| v.tail_median.is_none() && v.delta_from_first.is_none()));
}

#[test]
fn synthetic_data_is_always_labelled() {
    let t = Tmp::new();
    let (_, r) = sample_run(&t);
    assert!(report::render(&r).contains("合成測試資料，不是實測結果"));
    let q = quality::assess(&r);
    assert_eq!(q.check("origin").unwrap().status, Status::Fail);
    let runs = [r.clone(), r];
    let c = compare::compare(&runs);
    assert!(compare::render(&runs, &c).contains("包含合成測試資料"));
    assert!(c.warnings.iter().any(|w| w.contains("不是遊戲實測資料")));
}

#[test]
fn report_is_offline_and_escapes_labels() {
    let t = Tmp::new();
    let evil = "</script><img src=x onerror=alert(1)>";
    let mut m = meta("r", evil);
    m.note = evil.into();
    m.tags.insert(evil.into(), evil.into());
    let d = write(&t.0, m, &[("</script><img src=x onerror=alert(1)>", 40, 6.0, 6.0), ("a\",b", 40, 7.0, 7.0)], 1);
    let r = Run::load(&d).unwrap();
    assert_eq!(r.samples[20].scene, evil);
    let runs = [r.clone(), r.clone()];
    for h in [report::render(&r), compare::render(&runs, &compare::compare(&runs))] {
        assert!(!h.contains("<img"));
        assert_eq!(h.matches("</script>").count(), 2);
        let ext = h.replace("http://www.w3.org/2000/svg", "");
        assert!(!ext.contains("http://") && !ext.contains("https://") && !ext.contains("<link"));
        // 逐一檢查真正的標籤：去掉引號內的屬性值後，不得有會載入資源或執行程式的屬性
        let bare = |t: &str| t.split('"').step_by(2).collect::<String>();
        let tags =
            |s: &str| s.split('<').skip(1).filter_map(|p| p.split_once('>').map(|x| bare(x.0))).collect::<Vec<_>>();
        let markup = h.split("<script").next().unwrap();
        assert!(tags(markup).iter().all(|t| !t.contains("src=") && !t.contains("href=") && !t.contains("onerror=")));
        assert!(h.contains("default-src 'none'"));
    }
}

#[test]
fn survives_truncated_file_and_rejects_tampering() {
    let t = Tmp::new();
    let (d, r) = sample_run(&t);
    let p = d.join(store::SAMPLES);
    let text = fs::read_to_string(&p).unwrap();
    // 模擬寫到一半斷電
    fs::write(&p, &text[..text.len() - 40]).unwrap();
    let cut = Run::load(&d).unwrap();
    assert_eq!(cut.samples.len(), r.samples.len() - 1);
    assert!(cut.load_warnings[0].contains("最後一列不完整"));
    // 時間倒退
    let mut lines: Vec<&str> = text.split_inclusive("\r\n").collect();
    lines.swap(5, 6);
    fs::write(&p, lines.concat()).unwrap();
    assert!(Run::load(&d).unwrap_err().contains("沒有遞增"));
    // 非數字
    fs::write(&p, text.replacen(&fmt_number(8.0 * GIB), "NaN", 1)).unwrap();
    assert!(Run::load(&d).unwrap_err().contains("無法解析"));
}

#[test]
fn rebuild_is_reproducible_and_never_overwrites_other_runs() {
    let t = Tmp::new();
    let (d, _) = sample_run(&t);
    run::finalize(&d).unwrap();
    let read = |n: &str| fs::read(d.join(n)).unwrap();
    let before = (read(store::RUN_JSON), read(store::REPORT));
    run::finalize(&d).unwrap();
    assert_eq!(before, (read(store::RUN_JSON), read(store::REPORT)));
    let again = write(&t.0, meta("r", ""), RETAINED, 9);
    assert_eq!(again.file_name().unwrap(), "r-2");
    assert_eq!(Run::load(&again).unwrap().meta.run_id, "r-2");
}

#[test]
fn quality_checks_catch_bad_data() {
    let t = Tmp::new();
    let (_, good) = sample_run(&t);
    let status = |r: &Run, id: &str| quality::assess(r).check(id).unwrap().status;
    for id in ["interval", "clock", "invariants", "cross_ws", "gpu_counter", "overhead"] {
        assert_eq!(status(&good, id), Status::Pass, "{id}");
    }

    let mut r = good.clone();
    for s in &mut r.samples {
        s.values.set(M::ProcPrivateWs, Ok(99.0 * GIB));
    }
    assert_eq!(status(&r, "invariants"), Status::Fail);

    // API 回報成功卻固定給 0（Wine 的實際行為）
    let mut r = good.clone();
    for s in r.samples.iter_mut().filter(|s| s.phase == Phase::Game) {
        s.values.set(M::ProcPrivateBytes, Ok(0.0));
    }
    assert_eq!(status(&r, "invariants"), Status::Fail);

    let mut r = good.clone();
    for s in r.samples.iter_mut().filter(|s| s.phase == Phase::Game) {
        s.values.set(M::ProcGpuDedicated, Ok(20.0 * GIB));
    }
    assert_eq!(status(&r, "gpu_counter"), Status::Fail);

    // 沒有控制代碼時兩個來源相同，不可宣稱通過驗證
    let mut r = good.clone();
    r.meta.game.handle_access = "none：權限不足".into();
    assert_eq!(status(&r, "cross_ws"), Status::Unknown);

    assert_eq!(status(&good, "platform"), Status::Unknown);
    let mut r = good.clone();
    r.meta.origin = Origin::Live;
    assert_eq!(status(&r, "platform"), Status::Pass);
    // Windows Server 2025 與 Windows 11 24H2 的組建編號相同，不得誤判為 Windows 11
    r.meta.host.os_server = Some(true);
    assert_eq!(status(&r, "platform"), Status::Warn);
    r.meta.host.os_server = None;
    assert_eq!(status(&r, "platform"), Status::Unknown);
    r.meta.host.os_server = Some(false);
    r.meta.host.os_build = Some(19045);
    assert_eq!(status(&r, "platform"), Status::Warn);
    r.meta.host.compat_layer = Some("Wine 9.0".into());
    assert_eq!(status(&r, "platform"), Status::Fail);
    assert!(report::render(&r).contains("不是 Windows 實機"));

    let mut r = good;
    r.events.push(Event { t_ms: 0, utc_ms: 0, kind: EventKind::MissedTicks { count: 100 } });
    assert_eq!(status(&r, "interval"), Status::Fail);
}

#[test]
fn comparison_deltas_groups_and_warnings() {
    let t = Tmp::new();
    const LOWER: synthetic::Script = &[("主選單", 60, 5.0, 6.5), ("比賽中", 60, 6.0, 8.5)];
    const HIGHER: synthetic::Script = &[("主選單", 60, 6.0, 6.5), ("比賽中", 60, 8.0, 8.5)];
    let mk = |id: &str, c: &str, s, seed| Run::load(&write(&t.0, meta(id, c), s, seed)).unwrap();
    let mut runs = vec![mk("a1", "A", HIGHER, 1), mk("a2", "A", HIGHER, 2), mk("b1", "B", LOWER, 3)];
    runs[2].meta.host.total_physical_bytes = Some(8 * GIB as u64);
    let c = compare::compare(&runs);

    let row =
        c.rows.iter().find(|r| r.scene == "比賽中" && r.metric == M::ProcWs.def().id && r.stat == "median").unwrap();
    assert_eq!(row.values[0], Some(8.0 * GIB));
    assert_eq!(row.delta, vec![None, Some(0.0), Some(-2.0 * GIB)]);
    // 三份都 unavailable 的指標不列出
    assert!(!c.rows.iter().any(|r| r.metric == M::ProcHardFaults.def().id));

    let g = |m: M| c.groups.iter().find(|g| g.scene == "比賽中" && g.metric == m.def().id).unwrap();
    assert_eq!(g(M::ProcWs).overlaps_first, vec![None, Some(false)]);
    assert_eq!(g(M::ProcPrivateBytes).overlaps_first, vec![None, Some(true)]);

    assert!(c.warnings.iter().any(|w| w.contains("實體記憶體容量不同")));
    assert!(c.warnings.iter().any(|w| w.contains("條件「B」只有 1 份")));

    // 某份紀錄缺少場景時顯示 unavailable，不補值
    runs.push(mk("c1", "C", &[("閒置觀察", 60, 5.0, 5.0)], 4));
    let c = compare::compare(&runs);
    let row = c.rows.iter().find(|r| r.scene == "比賽中" && r.stat == "median").unwrap();
    assert_eq!((row.values[3], row.delta[3]), (None, None));
    assert!(compare::to_csv(&runs, &c).contains(UNAVAILABLE));
}
