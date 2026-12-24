//! 最小的時間格式化，避免為此引入時區資料庫。

/// 由 Unix 天數換算西元年月日（Howard Hinnant civil_from_days）。
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

struct Parts {
    y: i64,
    mo: u32,
    d: u32,
    h: i64,
    mi: i64,
    s: i64,
    ms: i64,
}

fn split(ms: i64) -> Parts {
    let (y, mo, d) = civil(ms.div_euclid(86_400_000));
    let r = ms.rem_euclid(86_400_000);
    Parts { y, mo, d, h: r / 3_600_000, mi: r / 60_000 % 60, s: r / 1000 % 60, ms: r % 1000 }
}

/// `2026-12-24T03:04:05.678Z`
pub fn utc_iso(ms: i64) -> String {
    let p = split(ms);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", p.y, p.mo, p.d, p.h, p.mi, p.s, p.ms)
}

/// `20261224-110405`，用於資料夾名稱
pub fn compact(ms: i64, offset_min: i32) -> String {
    let p = split(ms + i64::from(offset_min) * 60_000);
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", p.y, p.mo, p.d, p.h, p.mi, p.s)
}

/// `2026-12-24 11:04:05 (UTC+08:00)`
pub fn local(ms: i64, offset_min: i32) -> String {
    let p = split(ms + i64::from(offset_min) * 60_000);
    let sign = if offset_min < 0 { '-' } else { '+' };
    let o = offset_min.abs();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} (UTC{}{:02}:{:02})",
        p.y,
        p.mo,
        p.d,
        p.h,
        p.mi,
        p.s,
        sign,
        o / 60,
        o % 60
    )
}

/// `1:02:03` 或 `2:03`
pub fn duration(ms: i64) -> String {
    let neg = if ms < 0 { "-" } else { "" };
    let s = ms.abs() / 1000;
    if s >= 3600 {
        format!("{neg}{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{neg}{}:{:02}", s / 60, s % 60)
    }
}

pub fn now_utc_ms() -> i64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_millis() as i64),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_dates() {
        assert_eq!(utc_iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(utc_iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(utc_iso(1_798_081_445_678), "2026-12-24T03:04:05.678Z");
        assert_eq!(utc_iso(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(local(1_798_081_445_678, 480), "2026-12-24 11:04:05 (UTC+08:00)");
        assert_eq!(local(0, -210), "1969-12-31 20:30:00 (UTC-03:30)");
        assert_eq!(compact(1_798_081_445_678, 480), "20261224-110405");
        assert_eq!(duration(3_723_000), "1:02:03");
        assert_eq!(duration(-5_000), "-0:05");
    }
}
