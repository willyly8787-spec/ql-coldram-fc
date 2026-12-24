//! 即時監測主迴圈：等待遊戲 → 記錄 → 遊戲結束後繼續記錄系統 → 產生報告。

use crate::cli;
use crate::session::Session;
use crate::ticker::Ticker;
use crate::win::{self, hotkey, process, system, Collected, Collector};
use ql_coldram_core::config::Config;
use ql_coldram_core::model::*;
use ql_coldram_core::{timefmt, SCHEMA_VERSION, TOOL_VERSION};
use std::collections::VecDeque;
use std::io::BufRead;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub const INTERVAL: Duration = Duration::from_secs(1);
/// 每隔幾秒在主控台顯示一次狀態
const STATUS_EVERY: u64 = 10;

enum Input {
    Key(u8, Instant),
    Line(String, Instant),
}

fn spawn_stdin(tx: Sender<Input>) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(l) = line else { break };
            if tx.send(Input::Line(l, Instant::now())).is_err() {
                break;
            }
        }
    });
}

struct Active {
    session: Session,
    exe: String,
    pid: u32,
    /// Some 代表遊戲已結束，值為剩餘秒數
    post_left: Option<u32>,
    /// 已提醒過的其他同名行程
    twins: Vec<u32>,
}

pub fn run(o: cli::Monitor) -> Result<(), String> {
    let cfg = match &o.config {
        Some(p) => Config::parse(&std::fs::read_to_string(p).map_err(|e| format!("無法讀取 {}：{e}", p.display()))?)?,
        None => Config::default_config(),
    };
    if !win::single_instance() {
        return Err("已有另一個監測程式在執行，請先關閉它。".into());
    }
    win::install_ctrl_handler();
    let out = o.out.clone().unwrap_or_else(|| PathBuf::from(&cfg.monitor.out_dir));
    let host = system::host();
    println!("QL-ColdRAM FC Research v{TOOL_VERSION}，{}", host.os);
    if let Some(l) = &host.compat_layer {
        println!("注意：目前在 {l} 上執行，數值不代表 Windows。");
    }

    let (tx, rx) = channel();
    let keys: Vec<u8> = cfg.scenes.iter().map(|s| s.key).collect();
    let failed = hotkey::spawn(keys, tx.clone(), Input::Key);
    spawn_stdin(tx);
    println!("場景標記（Ctrl+Alt+數字）：");
    for s in &cfg.scenes {
        let bad = failed.iter().find(|f| f.0 == s.key);
        println!(
            "  {} {}{}",
            s.key,
            s.label,
            bad.map_or(String::new(), |f| format!("  熱鍵註冊失敗（錯誤碼 {}），請改在主控台輸入數字", f.1))
        );
    }

    let mut col = Collector::new(o.etw);
    if o.etw {
        match col.etw_status() {
            Ok(()) => println!("遊戲硬錯誤追蹤：已啟用"),
            Err(e) => println!("遊戲硬錯誤追蹤：unavailable，{e}"),
        }
    }
    let watch: Vec<&str> = cfg.games.iter().flat_map(|g| &g.exe).map(String::as_str).collect();
    println!("等待遊戲啟動：{}", watch.join("、"));

    let mut ring: VecDeque<Collected> = VecDeque::new();
    let mut active: Option<Active> = None;
    let mut tick = Ticker::new(Instant::now(), INTERVAL);
    let mut n = 0u64;
    let result = loop {
        if wait(&rx, tick.deadline(), &cfg, &mut active)? || win::stop_requested() {
            break Ok(());
        }

        // 遊戲是否結束
        if let Some(a) = &mut active {
            if a.post_left.is_none() && !col.target_alive() {
                a.session.event(Instant::now(), EventKind::ProcessExit { exe: a.exe.clone(), pid: a.pid })?;
                col.detach();
                a.post_left = Some(cfg.monitor.post_seconds);
                println!("{} 已結束，繼續記錄系統 {} 秒", a.exe, cfg.monitor.post_seconds);
            }
        }
        // 遊戲是否啟動；遊戲後階段若重新啟動，先收尾再開新紀錄
        if active.as_ref().is_none_or(|a| a.post_left.is_some()) {
            let hit = process::list()
                .unwrap_or_default()
                .into_iter()
                .find_map(|e| cfg.title_for_exe(&e.exe).map(|t| (t.to_string(), e)));
            if let Some((title, e)) = hit {
                if let Some(a) = active.take() {
                    finish(a, &col)?;
                }
                let game = col.attach(&title, &e.exe, e.pid, !o.no_handle, &cfg.monitor.game_drive);
                println!("偵測到 {}，PID {}", e.exe, e.pid);
                if game.handle_access != ql_coldram_core::quality::HANDLE_OK {
                    println!("未開啟遊戲行程（{}），改用系統效能計數器", game.handle_access);
                }
                let now = Instant::now();
                let start_utc_ms = ring.front().map_or_else(timefmt::now_utc_ms, |c| c.utc_ms);
                let offset = system::utc_offset_min();
                let meta = Meta {
                    schema_version: SCHEMA_VERSION,
                    tool_version: TOOL_VERSION.into(),
                    run_id: format!("{}_{title}", timefmt::compact(start_utc_ms, offset)),
                    origin: Origin::Live,
                    start_utc_ms,
                    utc_offset_min: offset,
                    interval_ms: INTERVAL.as_millis() as u64,
                    condition: o.condition.clone(),
                    note: o.note.clone(),
                    tags: o.tags.clone(),
                    game,
                    host: host.clone(),
                    etw_enabled: col.etw_status().is_ok(),
                };
                let mut session = Session::create(&out, meta, ring.front().map_or(now, |c| c.at))?;
                for c in ring.drain(..) {
                    session.push(&c, Phase::Pre)?;
                }
                session.event(now, EventKind::ProcessStart { exe: e.exe.clone(), pid: e.pid })?;
                for f in &failed {
                    session.event(
                        now,
                        EventKind::Warning {
                            message: format!("熱鍵 Ctrl+Alt+{} 註冊失敗，錯誤碼 {}", f.0, f.1)
                        },
                    )?;
                }
                println!("紀錄位置：{}", session.dir().display());
                active = Some(Active { session, exe: e.exe, pid: e.pid, post_left: None, twins: Vec::new() });
            }
        }
        // 同名行程可能是啟動器，監測到錯的對象時數值看起來仍然正常，所以必須提醒
        if n % STATUS_EVERY == 0 {
            if let Some(a) = active.as_mut().filter(|a| a.post_left.is_none()) {
                for e in process::list().unwrap_or_default() {
                    if e.pid != a.pid && cfg.title_for_exe(&e.exe).is_some() && !a.twins.contains(&e.pid) {
                        a.twins.push(e.pid);
                        let message = format!(
                            "另有 {}（PID {}）同時執行，目前監測的是 PID {}。請在工作管理員確認哪一個才是遊戲本體",
                            e.exe, e.pid, a.pid
                        );
                        println!("注意：{message}");
                        a.session.event(Instant::now(), EventKind::Warning { message })?;
                    }
                }
            }
        }

        let c = col.sample();
        match &mut active {
            Some(a) => {
                let phase = if a.post_left.is_some() { Phase::Post } else { Phase::Game };
                a.session.push(&c, phase)?;
                if n % STATUS_EVERY == 0 {
                    println!("{}", a.session.status(&c));
                }
            }
            None => {
                ring.push_back(c);
                while ring.len() > cfg.monitor.pre_seconds as usize {
                    ring.pop_front();
                }
            }
        }
        n += 1;

        let ended = match active.as_mut().and_then(|a| a.post_left.as_mut()) {
            Some(left) => {
                *left = left.saturating_sub(1);
                *left == 0
            }
            None => false,
        };
        if ended {
            finish(active.take().expect("剛確認存在"), &col)?;
            if o.once {
                break Ok(());
            }
            println!("等待遊戲啟動：{}", watch.join("、"));
        }

        let missed = tick.advance(Instant::now());
        if missed > 0 {
            if let Some(a) = &mut active {
                a.session.event(Instant::now(), EventKind::MissedTicks { count: missed })?;
            }
        }
    };
    if let Some(a) = active.take() {
        finish(a, &col)?;
    }
    win::mark_done();
    result
}

/// 等到下一個採樣時刻，期間處理場景標記。回傳 true 代表使用者要求結束。
fn wait(rx: &Receiver<Input>, until: Instant, cfg: &Config, active: &mut Option<Active>) -> Result<bool, String> {
    loop {
        if win::stop_requested() {
            return Ok(true);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        // 分段等待，按下 Ctrl+C 後最多 200ms 就會反應
        let (label, via, at) = match rx.recv_timeout(left.min(Duration::from_millis(200))) {
            Ok(Input::Key(k, at)) => match cfg.scene_for_key(k) {
                Some(l) => (l.to_string(), "熱鍵", at),
                None => continue,
            },
            Ok(Input::Line(l, at)) => {
                let l = l.trim();
                if l.eq_ignore_ascii_case("q") {
                    return Ok(true);
                }
                if l.is_empty() {
                    continue;
                }
                let preset = l.parse::<u8>().ok().and_then(|k| cfg.scene_for_key(k));
                (preset.unwrap_or(l).to_string(), "主控台", at)
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                std::thread::sleep(left.min(Duration::from_millis(200)));
                continue;
            }
        };
        match active {
            Some(a) if a.post_left.is_none() => {
                a.session.mark(at, &label, via)?;
                println!("已標記：{label}");
            }
            Some(_) => println!("遊戲已結束，未標記「{label}」"),
            None => println!("尚未偵測到遊戲，未標記「{label}」"),
        }
    }
}

fn finish(mut a: Active, col: &Collector) -> Result<(), String> {
    if col.etw_total() == Some(0) {
        a.session.event(
            Instant::now(),
            EventKind::Warning {
                message: "ETW 工作階段已啟用，但整段期間沒有收到任何硬錯誤事件，遊戲硬錯誤的 0 值無法確認".into(),
            },
        )?;
    }
    let dir = a.session.dir();
    match a.session.finish() {
        Ok((dir, _)) => println!("報告已產生：{}", dir.join("report.html").display()),
        // 原始樣本已寫入磁碟，報告失敗不影響資料
        Err(e) => println!("報告產生失敗：{e}。原始資料仍在 {}，可用 report 指令重試。", dir.display()),
    }
    Ok(())
}
