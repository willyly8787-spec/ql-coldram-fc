//! QL-ColdRAM FC Research v0.1：FC26 / FC27 唯讀監測工具。

mod cli;
#[cfg(any(windows, test))]
mod ticker;

#[cfg(windows)]
mod doctor;
#[cfg(windows)]
mod monitor;
#[cfg(windows)]
mod selftest;
#[cfg(windows)]
mod session;
#[cfg(windows)]
mod win;

use cli::Command;
use ql_coldram_core::{compare, metrics, report, run, store, TOOL_VERSION};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match cli::parse(&args).and_then(dispatch) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("錯誤：{e}");
            ExitCode::from(2)
        }
    }
}

fn dispatch(c: Command) -> Result<bool, String> {
    match c {
        Command::Help => print!("{}", cli::HELP),
        Command::Version => println!("ql-coldram {TOOL_VERSION}"),
        Command::Metrics => list_metrics(),
        Command::Report(d) => {
            run::finalize(&d)?;
            println!("報告已產生：{}", d.join(store::REPORT).display());
        }
        Command::Compare { runs, out } => compare_runs(&runs, &out)?,
        #[cfg(windows)]
        Command::Monitor(m) => monitor::run(m)?,
        #[cfg(windows)]
        Command::Doctor { etw, json } => doctor::run(etw, json.as_deref())?,
        #[cfg(windows)]
        Command::Selftest { size_mb, out, etw } => return selftest::run(size_mb, &out, etw),
        #[cfg(windows)]
        Command::Workload { size_mb } => selftest::workload(size_mb)?,
        #[cfg(not(windows))]
        _ => return Err("這個指令只能在 Windows 上執行。其他平台只支援 report、compare、metrics。".into()),
    }
    Ok(true)
}

fn list_metrics() {
    for scope in report::scope_order() {
        println!("【{}】", scope.label());
        for d in metrics::METRICS.iter().filter(|d| d.scope == scope) {
            println!(
                "  {}\n    {}（{}）\n    來源：{}\n    說明：{}",
                d.id,
                d.name,
                d.evidence.label(),
                d.source,
                d.note
            );
        }
        println!();
    }
}

fn compare_runs(dirs: &[PathBuf], out: &Path) -> Result<(), String> {
    let runs = dirs
        .iter()
        .map(|d| run::Run::load(d).map_err(|e| format!("{}：{e}", d.display())))
        .collect::<Result<Vec<_>, _>>()?;
    let c = compare::compare(&runs);
    std::fs::create_dir_all(out).map_err(|e| format!("無法建立 {}：{e}", out.display()))?;
    let w = |n: &str, s: String| std::fs::write(out.join(n), s).map_err(|e| format!("無法寫入 {n}：{e}"));
    w("compare.csv", compare::to_csv(&runs, &c))?;
    w("compare.json", serde_json::to_string_pretty(&compare::to_json(&runs, &c)).map_err(|e| e.to_string())?)?;
    w("compare.html", compare::render(&runs, &c))?;
    for x in &c.warnings {
        println!("注意：{x}");
    }
    println!("比較結果：{}", out.join("compare.html").display());
    Ok(())
}
