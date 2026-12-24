//! 設定檔。預設值直接取自 config/coldram.toml，兩者不會不同步。

use serde::Deserialize;

pub const DEFAULT_TOML: &str = include_str!("../../../config/coldram.toml");

/// 本專案的研究範圍。
pub const ALLOWED_TITLES: &[&str] = &["FC26", "FC27"];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub games: Vec<Game>,
    pub monitor: Monitor,
    #[serde(default)]
    pub scenes: Vec<Scene>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Game {
    pub title: String,
    pub exe: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Monitor {
    pub out_dir: String,
    pub pre_seconds: u32,
    pub post_seconds: u32,
    #[serde(default)]
    pub game_drive: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub key: u8,
    pub label: String,
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let c: Config =
            toml::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("設定檔格式錯誤：{e}"))?;
        c.validate()?;
        Ok(c)
    }

    pub fn default_config() -> Config {
        Config::parse(DEFAULT_TOML).expect("內建設定必須有效")
    }

    fn validate(&self) -> Result<(), String> {
        if self.games.is_empty() {
            return Err("設定檔至少要有一個 [[games]]".into());
        }
        for g in &self.games {
            if !ALLOWED_TITLES.contains(&g.title.as_str()) {
                return Err(format!("不支援的遊戲「{}」：本專案只研究 {}", g.title, ALLOWED_TITLES.join("、")));
            }
            if g.exe.is_empty() || g.exe.iter().any(|e| e.trim().is_empty() || e.contains(['\\', '/'])) {
                return Err(format!("{} 的 exe 只能填檔名，不可留空或包含路徑", g.title));
            }
        }
        if self.monitor.pre_seconds > 600 || self.monitor.post_seconds > 3600 {
            return Err("pre_seconds 上限 600，post_seconds 上限 3600".into());
        }
        let mut keys = [false; 10];
        for s in &self.scenes {
            if !(1..=9).contains(&s.key) || std::mem::replace(&mut keys[s.key as usize], true) {
                return Err(format!("場景按鍵 {} 重複或不在 1 到 9 之間", s.key));
            }
            if s.label.trim().is_empty() {
                return Err(format!("場景按鍵 {} 沒有名稱", s.key));
            }
        }
        Ok(())
    }

    /// 由執行檔名稱找出對應遊戲。
    pub fn title_for_exe(&self, exe: &str) -> Option<&str> {
        self.games.iter().find(|g| g.exe.iter().any(|e| e.eq_ignore_ascii_case(exe))).map(|g| g.title.as_str())
    }

    pub fn scene_for_key(&self, key: u8) -> Option<&str> {
        self.scenes.iter().find(|s| s.key == key).map(|s| s.label.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_games() {
        let c = Config::default_config();
        assert_eq!(c.title_for_exe("fc26.EXE"), Some("FC26"));
        assert_eq!(c.title_for_exe("FC27.exe"), Some("FC27"));
        assert_eq!(c.title_for_exe("FC25.exe"), None);
        assert_eq!(c.title_for_exe("xFC26.exe"), None);
        assert_eq!(c.scene_for_key(3), Some("比賽中"));
    }

    #[test]
    fn rejects_out_of_scope_and_bad_input() {
        let other = DEFAULT_TOML.replacen("title = \"FC26\"", "title = \"OtherGame\"", 1);
        assert!(Config::parse(&other).unwrap_err().contains("只研究"));
        let path = DEFAULT_TOML.replacen("\"FC26.exe\"", "\"C:\\\\FC26.exe\"", 1);
        assert!(Config::parse(&path).is_err());
        let dup = DEFAULT_TOML.replacen("key = 2", "key = 1", 1);
        assert!(Config::parse(&dup).unwrap_err().contains("重複"));
        assert!(Config::parse("games = 3").is_err());
        // Windows 記事本可能加上 BOM
        assert!(Config::parse(&format!("\u{feff}{DEFAULT_TOML}")).is_ok());
    }
}
