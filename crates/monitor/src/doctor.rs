//! 檢查這台電腦能取得哪些指標。遊戲執行中時檢查遊戲，否則檢查本程式自己。

use crate::win::{process, system, Collector};
use ql_coldram_core::config::Config;
use ql_coldram_core::html;
use ql_coldram_core::metrics::METRICS;
use ql_coldram_core::model::*;
use std::path::Path;

pub fn run(etw: bool, json: Option<&Path>) -> Result<(), String> {
    let cfg = Config::default_config();
    let host = system::host();
    let mut col = Collector::new(etw);
    let hit = process::list().unwrap_or_default().into_iter().find(|e| cfg.title_for_exe(&e.exe).is_some());
    let (title, exe, pid) = match hit {
        Some(e) => (cfg.title_for_exe(&e.exe).unwrap_or_default().to_string(), e.exe, e.pid),
        None => ("本程式".into(), "ql-coldram".into(), std::process::id()),
    };
    let game = col.attach(&title, &exe, pid, true, &cfg.monitor.game_drive);
    println!("作業系統：{}", host.os);
    println!("處理器：{}", host.cpu.as_deref().unwrap_or(UNAVAILABLE));
    println!("顯示卡：{}", if host.gpus.is_empty() { UNAVAILABLE.into() } else { host.gpus.join("、") });
    println!("實體記憶體：{}", host.total_physical_bytes.map_or(UNAVAILABLE.into(), |b| html::bytes(b as f64)));
    println!(
        "系統管理員權限：{}",
        match host.elevated {
            Some(true) => "有",
            Some(false) => "無",
            None => UNAVAILABLE,
        }
    );
    println!("行程計數器：{}", col.process_object());
    println!("檢查對象：{title}（{exe}，PID {pid}），行程存取：{}", game.handle_access);
    println!("所在磁碟：{}\n", game.disk_number.map_or(UNAVAILABLE.into(), |n| format!("實體磁碟 {n}")));

    let mut last = None;
    for _ in 0..3 {
        last = Some(col.sample());
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    let r = last.expect("至少採樣一次").readings;
    let mut rows = Vec::new();
    let mut ok = 0;
    for (d, v) in METRICS.iter().zip(r.iter()) {
        match v {
            Ok(x) => {
                ok += 1;
                println!("可取得       {}：{}", d.name, html::value(*x, d.unit));
            }
            Err(e) => println!("unavailable  {}：{e}", d.name),
        }
        rows.push(serde_json::json!({
            "metric": d.id, "available": v.is_ok(),
            "value": v.as_ref().ok().map(|x| json_number(*x)), "reason": v.as_ref().err(),
        }));
    }
    println!("\n{ok} / {} 項可取得", METRICS.len());
    if let Some(n) = col.etw_total() {
        println!("ETW 硬錯誤事件（全系統，這幾秒內）：{n} 筆");
    }
    if let Some(p) = json {
        let j = serde_json::json!({"host": host, "game": game, "process_counter_object": col.process_object(), "metrics": rows});
        std::fs::write(p, serde_json::to_vec_pretty(&j).map_err(|e| e.to_string())?)
            .map_err(|e| format!("無法寫入 {}：{e}", p.display()))?;
    }
    Ok(())
}
