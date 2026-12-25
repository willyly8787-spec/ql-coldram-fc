//! 以已知負載驗證量測。
//!
//! 啟動本程式自己的子行程，讓它認可、觸碰、閒置、運算、讀寫、釋放固定數量的資源，
//! 再用與監測遊戲完全相同的採集程式量測，比對結果是否符合已知答案。

use crate::monitor::INTERVAL;
use crate::session::Session;
use crate::ticker::Ticker;
use crate::win::{self, system, Collector};
use ql_coldram_core::html::{bytes, MIB};
use ql_coldram_core::metrics::M;
use ql_coldram_core::model::*;
use ql_coldram_core::{stats, timefmt, SCHEMA_VERSION, TOOL_VERSION};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

const PAGE: usize = 4096;
const IO_MB: usize = 64;

/// (指令, 場景名稱, 秒數)
const PHASES: &[(&str, &str, u32)] = &[
    ("baseline", "基準", 6),
    ("commit", "只認可不觸碰", 6),
    ("touch", "觸碰每一頁", 6),
    ("idle", "閒置持有", 8),
    ("cpu", "單執行緒滿載", 8),
    ("io", "寫入與讀回檔案", 6),
    ("free", "全部釋放", 6),
    ("mapped", "讀回未快取的檔案", 7),
];

/// 子行程本體。
pub fn workload(size_mb: u32) -> Result<(), String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let mut mem: Vec<u8> = Vec::new();
    let mut spin: Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)> = None;
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if let Some((stop, t)) = spin.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = t.join();
        }
        match line.trim() {
            "commit" => mem.reserve_exact(size_mb as usize * MIB as usize),
            "touch" => {
                let n = mem.capacity();
                let p = mem.as_mut_ptr();
                for i in (0..n).step_by(PAGE) {
                    // SAFETY: i 在已配置的容量內；只寫入，不讀取未初始化的內容。
                    unsafe { p.add(i).write_volatile(1) };
                }
            }
            "cpu" => {
                let stop = Arc::new(AtomicBool::new(false));
                let s = Arc::clone(&stop);
                spin = Some((
                    stop,
                    std::thread::spawn(move || {
                        while !s.load(Ordering::Relaxed) {
                            std::hint::spin_loop();
                        }
                    }),
                ));
            }
            "io" => io_load()?,
            "free" => mem = Vec::new(),
            "mapped" => mapped_load()?,
            "exit" => break,
            _ => {}
        }
        println!("ready");
        std::io::stdout().flush().map_err(|e| e.to_string())?;
    }
    drop(mem);
    Ok(())
}

fn temp_file(kind: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("ql-coldram-selftest-{}-{kind}.tmp", std::process::id()))
}

fn mapped_load() -> Result<(), String> {
    let path = temp_file("mapped");
    let r = win::mapped::fault_in_uncached(&path, IO_MB);
    let _ = std::fs::remove_file(&path);
    r.map_err(|e| format!("自我測試檔案對應失敗：{e}"))
}

fn io_load() -> Result<(), String> {
    let path = temp_file("io");
    let r = (|| -> std::io::Result<()> {
        let chunk = vec![0xA5u8; MIB as usize];
        let mut f = std::fs::File::create(&path)?;
        for _ in 0..IO_MB {
            f.write_all(&chunk)?;
        }
        f.sync_all()?;
        drop(f);
        let mut f = std::fs::File::open(&path)?;
        let mut b = vec![0u8; MIB as usize];
        while f.read(&mut b)? > 0 {}
        Ok(())
    })();
    let _ = std::fs::remove_file(&path);
    r.map_err(|e| format!("自我測試檔案讀寫失敗：{e}"))
}

#[derive(Serialize)]
struct Outcome {
    id: &'static str,
    title: String,
    /// None 代表指標 unavailable，無法驗證
    passed: Option<bool>,
    expected: String,
    measured: String,
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        // 只會結束自己啟動的子行程
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn run(size_mb: u32, out: &Path, etw: bool) -> Result<bool, String> {
    win::install_ctrl_handler();
    let host = system::host();
    let need = f64::from(size_mb) * MIB;
    let perf = system::performance().map_err(|e| e.to_string())?;
    if need * 2.0 > perf.available as f64 {
        return Err(format!(
            "可用實體記憶體只有 {}，不足以安全測試 {size_mb} MiB，請用 --size-mb 調小。",
            bytes(perf.available as f64)
        ));
    }
    println!("自我測試：{size_mb} MiB，約 {} 秒", PHASES.iter().map(|p| p.2).sum::<u32>() + 3);

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(&exe)
        .args(["__workload", &size_mb.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("無法啟動測試子行程：{e}"))?;
    let mut to = child.stdin.take().ok_or("子行程沒有標準輸入")?;
    let mut from = BufReader::new(child.stdout.take().ok_or("子行程沒有標準輸出")?);
    let mut child = ChildGuard(child);

    let mut col = Collector::new(etw);
    let name = exe.file_name().map_or("ql-coldram.exe".into(), |n| n.to_string_lossy().into_owned());
    // 監測暫存檔所在的磁碟，才能用已知的讀寫量核對
    let game = col.attach("selftest", &name, child.0.id(), true, &std::env::temp_dir().to_string_lossy());
    let start = timefmt::now_utc_ms();
    let offset = system::utc_offset_min();
    let t0 = Instant::now();
    let meta = Meta {
        schema_version: SCHEMA_VERSION,
        tool_version: TOOL_VERSION.into(),
        run_id: format!("{}_selftest", timefmt::compact(start, offset)),
        origin: Origin::Selftest,
        start_utc_ms: start,
        utc_offset_min: offset,
        interval_ms: INTERVAL.as_millis() as u64,
        condition: format!("selftest {size_mb} MiB"),
        note: String::new(),
        tags: BTreeMap::new(),
        game,
        host: host.clone(),
        etw_enabled: col.etw_status().is_ok(),
    };
    let mut session = Session::create(out, meta, t0)?;
    let mut tick = Ticker::new(t0, INTERVAL);
    let mut data: BTreeMap<&str, Vec<(Readings, f64)>> = BTreeMap::new();
    let mut prev = t0;
    for (cmd, label, secs) in PHASES {
        session.mark(Instant::now(), label, "自我測試")?;
        println!("  {label}");
        writeln!(to, "{cmd}").and_then(|()| to.flush()).map_err(|e| format!("子行程已中斷：{e}"))?;
        let mut line = String::new();
        from.read_line(&mut line).map_err(|e| e.to_string())?;
        if line.trim() != "ready" {
            return Err(format!("子行程在「{label}」階段失敗"));
        }
        for _ in 0..*secs {
            std::thread::sleep(tick.deadline().saturating_duration_since(Instant::now()));
            if win::stop_requested() {
                return Err("使用者中止自我測試".into());
            }
            let c = col.sample();
            session.push(&c, Phase::Game)?;
            data.entry(cmd).or_default().push((c.readings.clone(), c.at.duration_since(prev).as_secs_f64()));
            prev = c.at;
            let missed = tick.advance(Instant::now());
            if missed > 0 {
                session.event(Instant::now(), EventKind::MissedTicks { count: missed })?;
            }
        }
    }
    let alive_before = col.target_alive();
    let _ = writeln!(to, "exit").and_then(|()| to.flush());
    drop(to);
    child.0.wait().map_err(|e| e.to_string())?;
    let alive_after = col.target_alive();
    session.event(Instant::now(), EventKind::ProcessExit { exe: name, pid: child.0.id() })?;
    col.detach();

    let mut results = evaluate(&data, need, system::logical_cpus());
    results.push(Outcome {
        id: "exit_detection",
        title: "行程結束偵測".into(),
        passed: Some(alive_before && !alive_after),
        expected: "結束前為執行中，結束後為已結束".into(),
        measured: format!("結束前{}，結束後{}", yes(alive_before), yes(alive_after)),
    });
    let (dir, _) = session.finish()?;
    let json = serde_json::json!({
        "tool_version": TOOL_VERSION, "size_mb": size_mb, "host": host,
        "process_counter_object": col.process_object(), "results": results,
    });
    std::fs::write(dir.join("selftest.json"), serde_json::to_vec_pretty(&json).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;

    println!();
    for r in &results {
        let s = match r.passed {
            Some(true) => "通過    ",
            Some(false) => "未通過  ",
            None => "無法驗證",
        };
        println!("{s}  {}\n          預期：{}\n          實測：{}", r.title, r.expected, r.measured);
    }
    if let Some(l) = &host.compat_layer {
        println!("\n目前在 {l} 上執行，此結果只能證明程式流程正常，不能證明 Windows 上的準確度。");
    }
    println!("\n完整紀錄：{}", dir.display());
    Ok(results.iter().all(|r| r.passed != Some(false)))
}

fn yes(b: bool) -> &'static str {
    if b {
        "執行中"
    } else {
        "已結束"
    }
}

type Data<'a> = BTreeMap<&'a str, Vec<(Readings, f64)>>;

/// 每個階段最後 3 筆的中位數。
fn level(d: &Data, phase: &str, m: M) -> Option<f64> {
    let v: Vec<f64> = d.get(phase)?.iter().rev().take(3).filter_map(|r| r.0.value(m)).collect();
    if v.len() == 3 {
        stats::median(&v)
    } else {
        None
    }
}

/// 階段內的總量：速率乘以實際間隔後加總。任何一筆取不到就不計算。
fn total(d: &Data, phase: &str, m: M) -> Option<f64> {
    d.get(phase)?.iter().map(|(r, dt)| r.value(m).map(|v| v * dt)).sum()
}

fn evaluate(d: &Data, need: f64, cpus: u32) -> Vec<Outcome> {
    let mut out = Vec::new();
    let mut delta = |id, title: &str, m: M, from: &str, to: &str, want: f64| {
        let got = level(d, to, m).zip(level(d, from, m)).map(|(a, b)| a - b);
        // 容許 5% 加 4 MiB，涵蓋執行階段自身的配置
        let tol = need * 0.05 + 4.0 * MIB;
        out.push(Outcome {
            id,
            title: title.into(),
            passed: got.map(|g| (g - want).abs() <= tol),
            expected: format!("變化 {:.0} MiB，容許誤差 {:.0} MiB", want / MIB, tol / MIB),
            measured: got.map_or(UNAVAILABLE.into(), |g| format!("變化 {:.1} MiB", g / MIB)),
        });
    };
    delta("commit_private", "認可後 Private Bytes 增加", M::ProcPrivateBytes, "baseline", "commit", need);
    delta("commit_ws", "只認可時 Working Set 不變", M::ProcWs, "baseline", "commit", 0.0);
    delta("touch_ws", "觸碰後 Working Set 增加", M::ProcWs, "commit", "touch", need);
    delta("touch_private_ws", "觸碰後 Private Working Set 增加", M::ProcPrivateWs, "commit", "touch", need);
    delta("idle_ws", "閒置持有時 Working Set 維持不變", M::ProcWs, "touch", "idle", 0.0);
    delta("free_ws", "釋放後 Working Set 減少", M::ProcWs, "io", "free", -need);
    delta("free_private", "釋放後 Private Bytes 減少", M::ProcPrivateBytes, "io", "free", -need);

    let faults = total(d, "touch", M::ProcPageFaults);
    let pages = need / PAGE as f64;
    out.push(Outcome {
        id: "touch_faults",
        title: "觸碰時產生頁面錯誤".into(),
        // 系統可能一次處理多頁（最多 64 KiB），因此只檢查合理範圍
        passed: faults.map(|f| f >= pages / 16.0 * 0.95 && f <= pages * 1.2 + 5000.0),
        expected: format!("介於 {:.0} 與 {:.0} 次之間", pages / 16.0 * 0.95, pages * 1.2 + 5000.0),
        measured: faults.map_or(UNAVAILABLE.into(), |f| format!("{f:.0} 次")),
    });

    let want = 100.0 / f64::from(cpus.max(1));
    let cpu = level(d, "cpu", M::ProcCpu);
    out.push(Outcome {
        id: "cpu",
        title: "單執行緒滿載的 CPU 使用率".into(),
        passed: cpu.map(|c| (c - want).abs() <= want * 0.15),
        expected: format!("{want:.2}%（{cpus} 個邏輯處理器），容許相對誤差 15%"),
        measured: cpu.map_or(UNAVAILABLE.into(), |c| format!("{c:.2}%")),
    });

    let want = IO_MB as f64 * MIB;
    for (id, title, m) in [("io_write", "檔案寫入量", M::ProcWrite), ("io_read", "檔案讀取量", M::ProcRead)] {
        let got = total(d, "io", m);
        out.push(Outcome {
            id,
            title: title.into(),
            passed: got.map(|g| (g - want).abs() <= want * 0.05),
            expected: format!("{IO_MB} MiB，容許誤差 5%"),
            measured: got.map_or(UNAVAILABLE.into(), |g| format!("{:.1} MiB", g / MIB)),
        });
    }

    for (id, title, a, b) in [
        ("cross_ws", "Working Set 兩個來源一致", M::ProcWs, M::ChkPdhWs),
        ("cross_private", "Private Bytes 兩個來源一致", M::ProcPrivateBytes, M::ChkPdhPrivateBytes),
    ] {
        let diff = level(d, "idle", a).zip(level(d, "idle", b)).map(|(x, y)| (x - y).abs() / x * 100.0);
        out.push(Outcome {
            id,
            title: title.into(),
            passed: diff.map(|p| p <= 2.0),
            expected: "閒置階段相差 2% 以內".into(),
            measured: diff.map_or(UNAVAILABLE.into(), |p| format!("相差 {p:.3}%")),
        });
    }
    out.extend(evaluate_mapped(d));
    out
}

/// 硬錯誤與磁碟計數器。系統層級的數值含其他程式，所以只檢查下限。
fn evaluate_mapped(d: &Data) -> Vec<Outcome> {
    let size = IO_MB as f64 * MIB;
    let pages = size / PAGE as f64;
    // 一次硬錯誤可帶入多頁，以每次最多 2 MiB 估計下限
    let min_faults = size / (2.0 * MIB);
    let faults = total(d, "mapped", M::ProcHardFaults);
    let input = total(d, "mapped", M::SysPagesInput);
    let read = total(d, "mapped", M::DiskRead);
    let write = total(d, "mapped", M::DiskWrite);
    // 防毒軟體可能先把檔案讀進快取，此時沒有硬錯誤是正確的，不能算工具出錯
    let loaded = faults.is_some_and(|v| v >= min_faults)
        || input.is_some_and(|v| v >= pages * 0.9)
        || read.is_some_and(|v| v >= size * 0.9);
    let mut out = Vec::new();
    let mut add = |id, title: &str, ok: Option<bool>, needs_load: bool, expected: String, got: Option<String>| {
        let skip = needs_load && !loaded && got.is_some();
        out.push(Outcome {
            id,
            title: title.into(),
            passed: if skip { None } else { ok },
            expected,
            measured: match got {
                None => UNAVAILABLE.into(),
                Some(g) if skip => format!("{g}。檔案可能已在快取中，負載沒有成立"),
                Some(g) => g,
            },
        });
    };
    add(
        "hard_faults",
        "遊戲硬錯誤次數（ETW）",
        faults.map(|v| v >= min_faults && v <= pages * 1.05),
        true,
        format!("介於 {min_faults:.0} 與 {:.0} 次之間", pages * 1.05),
        faults.map(|v| format!("{v:.0} 次")),
    );
    add(
        "pages_input",
        "分頁讀入（系統）",
        input.map(|v| v >= pages * 0.9),
        true,
        format!("至少 {:.0} 頁", pages * 0.9),
        input.map(|v| format!("{v:.0} 頁")),
    );
    add(
        "disk_read",
        "磁碟讀取量",
        read.map(|v| v >= size * 0.9),
        true,
        format!("至少 {:.0} MiB", size * 0.9 / MIB),
        read.map(|v| format!("{:.1} MiB", v / MIB)),
    );
    add(
        "disk_write",
        "磁碟寫入量",
        write.map(|v| v >= size * 0.9),
        false,
        format!("至少 {:.0} MiB", size * 0.9 / MIB),
        write.map(|v| format!("{:.1} MiB", v / MIB)),
    );
    let lat: Vec<f64> =
        d.get("mapped").into_iter().flatten().filter_map(|(r, _)| r.value(M::DiskWriteLatency)).collect();
    add(
        "disk_latency",
        "磁碟寫入延遲（只檢查合理範圍）",
        (!lat.is_empty()).then(|| lat.iter().all(|v| *v > 0.0 && *v < 5000.0)),
        false,
        "有寫入時可取得，且介於 0 與 5000 ms 之間".into(),
        stats::median(&lat).map(|v| format!("{} 筆，中位數 {v:.2} ms", lat.len())),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_is_never_a_pass() {
        let empty = || Readings::all_unavailable(Code::CounterMissing.into());
        let mut d: Data = BTreeMap::new();
        for p in PHASES {
            d.insert(p.0, vec![(empty(), 1.0); 5]);
        }
        let r = evaluate(&d, 512.0 * MIB, 16);
        assert!(r.iter().all(|o| o.passed.is_none() && o.measured == UNAVAILABLE));
    }

    #[test]
    fn mapped_checks_separate_tool_errors_from_missing_load() {
        let run = |faults: f64, input: f64, read_mib: f64| {
            let mut r = Readings::all_unavailable(Code::CounterMissing.into());
            r.set(M::ProcHardFaults, Ok(faults));
            r.set(M::SysPagesInput, Ok(input));
            r.set(M::DiskRead, Ok(read_mib * MIB));
            let d: Data = BTreeMap::from([("mapped", vec![(r, 1.0)])]);
            evaluate_mapped(&d).iter().take(3).map(|o| o.passed).collect::<Vec<_>>()
        };
        assert_eq!(run(1000.0, 16384.0, 64.0), [Some(true); 3]);
        // 磁碟確實讀取了，但沒有收到事件：工具有問題
        assert_eq!(run(0.0, 16384.0, 64.0), [Some(false), Some(true), Some(true)]);
        // 三者都沒有：檔案已在快取，不能判定
        assert_eq!(run(0.0, 0.0, 0.0), [None; 3]);
    }
}
