//! 命令列解析。

use std::collections::BTreeMap;
use std::path::PathBuf;

pub const HELP: &str = "\
QL-ColdRAM FC Research：FC26 / FC27 唯讀記憶體監測工具

用法：ql-coldram <指令> [選項]

指令：
  monitor            等待遊戲啟動，每秒記錄一次，遊戲結束後產生報告
  doctor             檢查這台電腦能取得哪些指標
  selftest           以已知負載驗證量測是否正確（約 50 秒）
  report <資料夾>    由原始紀錄重新產生 run.json 與 report.html
  compare <資料夾>…  比較兩份以上的紀錄，第一份為基準
  metrics            列出所有指標的定義、來源與限制

monitor 選項：
  --config <檔案>    設定檔，預設使用內建值
  --out <資料夾>     紀錄存放位置
  --condition <文字> 實驗條件，比較時以此分組
  --note <文字>      備註
  --tag <名稱=值>    其他標籤，例如 game_version=1.2，可重複
  --etw              記錄遊戲的硬錯誤，需要系統管理員
  --no-handle        完全不開啟遊戲行程，只用系統效能計數器
  --once             記錄一次遊戲後結束程式

doctor 選項：--etw、--json <檔案>
selftest 選項：--size-mb <64 到 8192，預設 512>、--out <資料夾>、--etw
compare 選項：--out <資料夾>，預設 compare

監測中：Ctrl+Alt+數字標記場景；在主控台輸入數字或任意文字後按 Enter 也可以。
        輸入 q 或按 Ctrl+C 結束並產生報告。
";

#[derive(Debug, PartialEq)]
pub enum Command {
    Help,
    Version,
    Monitor(Monitor),
    Doctor {
        etw: bool,
        json: Option<PathBuf>,
    },
    Selftest {
        size_mb: u32,
        out: PathBuf,
        etw: bool,
    },
    Report(PathBuf),
    Compare {
        runs: Vec<PathBuf>,
        out: PathBuf,
    },
    Metrics,
    /// selftest 啟動的子行程，不列在說明中
    Workload {
        size_mb: u32,
    },
}

#[derive(Debug, Default, PartialEq)]
pub struct Monitor {
    pub config: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub condition: String,
    pub note: String,
    pub tags: BTreeMap<String, String>,
    pub etw: bool,
    pub no_handle: bool,
    pub once: bool,
}

pub fn parse(args: &[String]) -> Result<Command, String> {
    let mut it = args.iter().map(String::as_str);
    let Some(cmd) = it.next() else { return Ok(Command::Help) };
    let rest: Vec<&str> = it.collect();
    let mut p = Parser { args: rest, pos: 0 };
    let c = match cmd {
        "help" | "--help" | "-h" | "/?" => Command::Help,
        "version" | "--version" | "-V" => Command::Version,
        "metrics" => Command::Metrics,
        "monitor" => {
            let mut m = Monitor::default();
            while let Some(a) = p.next() {
                match a {
                    "--config" => m.config = Some(p.value(a)?.into()),
                    "--out" => m.out = Some(p.value(a)?.into()),
                    "--condition" => m.condition = p.value(a)?.trim().into(),
                    "--note" => m.note = p.value(a)?.into(),
                    "--tag" => {
                        let v = p.value(a)?;
                        let (k, v) = v.split_once('=').ok_or(format!("--tag 需要「名稱=值」格式，收到「{v}」"))?;
                        if k.trim().is_empty() {
                            return Err("--tag 的名稱不可留空".into());
                        }
                        m.tags.insert(k.trim().into(), v.trim().into());
                    }
                    "--etw" => m.etw = true,
                    "--no-handle" => m.no_handle = true,
                    "--once" => m.once = true,
                    _ => return Err(unknown(a)),
                }
            }
            Command::Monitor(m)
        }
        "doctor" => {
            let (mut etw, mut json) = (false, None);
            while let Some(a) = p.next() {
                match a {
                    "--etw" => etw = true,
                    "--json" => json = Some(p.value(a)?.into()),
                    _ => return Err(unknown(a)),
                }
            }
            Command::Doctor { etw, json }
        }
        "selftest" => {
            let (mut size_mb, mut out, mut etw) = (512, PathBuf::from("runs"), false);
            while let Some(a) = p.next() {
                match a {
                    "--size-mb" => size_mb = size(p.value(a)?)?,
                    "--out" => out = p.value(a)?.into(),
                    "--etw" => etw = true,
                    _ => return Err(unknown(a)),
                }
            }
            Command::Selftest { size_mb, out, etw }
        }
        "__workload" => Command::Workload { size_mb: size(p.value("__workload")?)? },
        "report" => {
            let d = p.next().ok_or("report 需要一個紀錄資料夾")?;
            if let Some(x) = p.next() {
                return Err(unknown(x));
            }
            Command::Report(d.into())
        }
        "compare" => {
            let (mut runs, mut out) = (Vec::new(), PathBuf::from("compare"));
            while let Some(a) = p.next() {
                match a {
                    "--out" => out = p.value(a)?.into(),
                    a if a.starts_with("--") => return Err(unknown(a)),
                    a => runs.push(a.into()),
                }
            }
            if runs.len() < 2 {
                return Err("compare 至少需要兩個紀錄資料夾".into());
            }
            Command::Compare { runs, out }
        }
        other => return Err(format!("不認識的指令「{other}」，請執行 ql-coldram help 查看用法")),
    };
    Ok(c)
}

fn unknown(a: &str) -> String {
    format!("不認識的選項「{a}」，請執行 ql-coldram help 查看用法")
}

fn size(s: &str) -> Result<u32, String> {
    s.parse().ok().filter(|n| (64..=8192).contains(n)).ok_or(format!("大小必須是 64 到 8192 的整數，收到「{s}」"))
}

struct Parser<'a> {
    args: Vec<&'a str>,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn next(&mut self) -> Option<&'a str> {
        let a = self.args.get(self.pos).copied();
        self.pos += 1;
        a
    }
    fn value(&mut self, opt: &str) -> Result<&'a str, String> {
        self.next().ok_or(format!("{opt} 後面缺少值"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &[&str]) -> Result<Command, String> {
        parse(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn parses_monitor() {
        let Command::Monitor(m) =
            p(&["monitor", "--condition", "8GB", "--tag", "game_version=1.2", "--tag", "driver=x=y", "--once"])
                .unwrap()
        else {
            panic!()
        };
        assert_eq!(m.condition, "8GB");
        assert_eq!(m.tags["game_version"], "1.2");
        assert_eq!(m.tags["driver"], "x=y");
        assert!(m.once && !m.etw && !m.no_handle);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(p(&["monitor", "--condition"]).is_err());
        assert!(p(&["monitor", "--empty-working-set"]).is_err());
        assert!(p(&["monitor", "--tag", "=v"]).is_err());
        assert!(p(&["compare", "a"]).is_err());
        assert!(p(&["selftest", "--size-mb", "9"]).is_err());
        assert!(p(&["report"]).is_err());
        assert!(p(&["trim"]).is_err());
        assert_eq!(p(&[]).unwrap(), Command::Help);
    }
}
