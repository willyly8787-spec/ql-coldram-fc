//! 最小 CSV 讀寫（RFC 4180 引號規則）。

use std::borrow::Cow;

pub fn field(s: &str) -> Cow<'_, str> {
    if s.contains([',', '"', '\n', '\r']) {
        Cow::Owned(format!("\"{}\"", s.replace('"', "\"\"")))
    } else {
        Cow::Borrowed(s)
    }
}

pub fn row<I, S>(fields: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = String::new();
    for (i, f) in fields.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&field(f.as_ref()));
    }
    out.push_str("\r\n");
    out
}

/// 解析整份 CSV。第二個回傳值為 true 時，代表檔案結尾不完整（例如當機時寫到一半）。
pub fn parse(text: &str) -> (Vec<Vec<String>>, bool) {
    let text = text.trim_start_matches('\u{feff}');
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' if quoted && it.peek() == Some(&'"') => {
                it.next();
                cur.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cur.is_empty() => quoted = true,
            ',' if !quoted => row.push(std::mem::take(&mut cur)),
            '\r' if !quoted && it.peek() == Some(&'\n') => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cur));
                rows.push(std::mem::take(&mut row));
            }
            c => cur.push(c),
        }
    }
    let truncated = quoted || !cur.is_empty() || !row.is_empty();
    if truncated {
        row.push(cur);
        rows.push(row);
    }
    (rows, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_special_characters() {
        let fields = ["a", "比賽,\"加時\"", "", "多\n行", "unavailable"];
        let text = format!("\u{feff}{}{}", row(fields), row(["1", "2", "3", "4", "5"]));
        let (rows, truncated) = parse(&text);
        assert!(!truncated);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], fields);
    }

    #[test]
    fn detects_truncated_tail() {
        let (rows, truncated) = parse("a,b\r\n1,2\r\n3,");
        assert!(truncated);
        assert_eq!(rows.len(), 3);
        assert!(!parse("a,b\r\n1,2\r\n").1);
    }
}
