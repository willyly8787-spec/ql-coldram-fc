//! HTML 片段工具。所有外來文字（場景名稱、備註、錯誤訊息）都必須經過 `esc`。

use crate::metrics::Unit;
use serde_json::Value;

pub const CSS: &str = include_str!("report.css");
pub const JS: &str = include_str!("report.js");

pub const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
pub const MIB: f64 = 1024.0 * 1024.0;

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// 嵌入 script 標籤的 JSON；跳脫 `<` 以免資料中的 `</script>` 截斷頁面。
pub fn json_script(v: &Value) -> String {
    v.to_string().replace('<', "\\u003c").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

pub fn bytes(v: f64) -> String {
    if v.abs() >= GIB {
        format!("{:.2} GiB", v / GIB)
    } else {
        format!("{:.0} MiB", v / MIB)
    }
}

pub fn value(v: f64, unit: Unit) -> String {
    match unit {
        Unit::Bytes => bytes(v),
        Unit::BytesPerSec => format!("{:.2} MiB/s", v / MIB),
        Unit::PerSec => {
            if v.abs() >= 100.0 {
                format!("{v:.0} /s")
            } else {
                format!("{v:.1} /s")
            }
        }
        Unit::Percent => format!("{v:.1}%"),
        Unit::Millis => format!("{v:.2} ms"),
    }
}

pub fn signed(v: f64, unit: Unit) -> String {
    let s = value(v.abs(), unit);
    // 四捨五入後為零時不顯示正負號
    if !s.chars().any(|c| ('1'..='9').contains(&c)) {
        s
    } else if v < 0.0 {
        format!("−{s}")
    } else {
        format!("+{s}")
    }
}

pub fn opt(v: Option<f64>, unit: Unit) -> String {
    v.map_or_else(|| "<span class=\"na\">unavailable</span>".into(), |x| esc(&value(x, unit)))
}

pub struct Table {
    html: String,
}

impl Table {
    /// `num_from`：從第幾欄開始靠右對齊數字。
    pub fn new(caption: &str, heads: &[String], num_from: usize) -> Table {
        let mut html = format!(
            "<div class=\"scroll\" tabindex=\"0\" role=\"region\" aria-label=\"{0}\"><table class=\"n{num_from}\"><caption>{0}</caption><thead><tr>",
            esc(caption)
        );
        for (i, h) in heads.iter().enumerate() {
            html.push_str(&format!(
                "<th scope=\"col\"{}>{}</th>",
                if i >= num_from { " class=\"num\"" } else { "" },
                esc(h)
            ));
        }
        html.push_str("</tr></thead><tbody>");
        Table { html }
    }
    /// 每格必須是已跳脫的 HTML。
    pub fn row(&mut self, cells: &[String], num_from: usize) {
        self.html.push_str("<tr>");
        for (i, c) in cells.iter().enumerate() {
            match i {
                0 => self.html.push_str(&format!("<th scope=\"row\">{c}</th>")),
                i if i >= num_from => self.html.push_str(&format!("<td class=\"num\">{c}</td>")),
                _ => self.html.push_str(&format!("<td>{c}</td>")),
            }
        }
        self.html.push_str("</tr>");
    }
    pub fn done(self) -> String {
        self.html + "</tbody></table></div>"
    }
}

/// 完整頁面。內容安全政策禁止任何外部連線，確保報告真正離線。
pub fn page(title: &str, body: &str, payload: &Value) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-Hant\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:\">\n\
<title>{}</title>\n<style>{CSS}</style>\n</head>\n<body>\n<main>\n{body}\n</main>\n\
<script type=\"application/json\" id=\"data\">{}</script>\n<script>{JS}</script>\n</body>\n</html>\n",
        esc(title),
        json_script(payload)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping() {
        assert_eq!(esc("<b a=\"x\">&'"), "&lt;b a=&quot;x&quot;&gt;&amp;&#39;");
        let v = serde_json::json!({"s": "</script><script>alert(1)</script>"});
        assert!(!json_script(&v).contains('<'));
        assert_eq!(serde_json::from_str::<Value>(&json_script(&v)).unwrap(), v);
    }

    #[test]
    fn number_text() {
        assert_eq!(bytes(8.0 * GIB), "8.00 GiB");
        assert_eq!(bytes(512.0 * MIB), "512 MiB");
        assert_eq!(signed(-2.0 * GIB, Unit::Bytes), "−2.00 GiB");
        assert_eq!(signed(1000.0, Unit::Bytes), "0 MiB");
        assert!(opt(None, Unit::Bytes).contains("unavailable"));
    }
}
