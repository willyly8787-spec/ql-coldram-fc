//! 描述統計。所有函式只接受有效數值，並回報有效筆數，不對缺漏值補值。

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    /// 有效樣本數
    pub n: usize,
    pub min: f64,
    pub median: f64,
    pub mean: f64,
    pub p95: f64,
    pub max: f64,
    pub first: f64,
    pub last: f64,
}

pub fn summary(values: &[f64]) -> Option<Summary> {
    if values.is_empty() {
        return None;
    }
    let mut s = values.to_vec();
    s.sort_by(f64::total_cmp);
    Some(Summary {
        n: s.len(),
        min: s[0],
        median: quantile(&s, 0.5),
        mean: s.iter().sum::<f64>() / s.len() as f64,
        p95: quantile(&s, 0.95),
        max: s[s.len() - 1],
        first: values[0],
        last: values[values.len() - 1],
    })
}

/// 線性內插分位數（與 NumPy 預設相同），輸入必須已排序。
pub fn quantile(sorted: &[f64], q: f64) -> f64 {
    let pos = (sorted.len() - 1) as f64 * q;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
}

pub fn median(values: &[f64]) -> Option<f64> {
    summary(values).map(|s| s.median)
}

/// 最小平方法斜率，單位為「每分鐘」。點數不足或時間沒有前進時回傳 None。
pub fn slope_per_min(points: &[(f64, f64)]) -> Option<f64> {
    if points.len() < 10 {
        return None;
    }
    let n = points.len() as f64;
    let (mt, mv) = (points.iter().map(|p| p.0).sum::<f64>() / n, points.iter().map(|p| p.1).sum::<f64>() / n);
    let (mut num, mut den) = (0.0, 0.0);
    for (t, v) in points {
        num += (t - mt) * (v - mv);
        den += (t - mt) * (t - mt);
    }
    (den > 0.0).then(|| num / den * 60.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        let s = summary(&[4.0, 1.0, 3.0, 2.0]).unwrap();
        assert_eq!((s.n, s.min, s.median, s.mean, s.max), (4, 1.0, 2.5, 2.5, 4.0));
        assert_eq!((s.first, s.last), (4.0, 2.0));
        assert!((s.p95 - 3.85).abs() < 1e-9);
        assert!(summary(&[]).is_none());
        assert_eq!(median(&[7.0]), Some(7.0));
    }

    #[test]
    fn slope() {
        let pts: Vec<_> = (0..60).map(|i| (i as f64, 100.0 + 2.0 * i as f64)).collect();
        assert!((slope_per_min(&pts).unwrap() - 120.0).abs() < 1e-9);
        assert!(slope_per_min(&pts[..5]).is_none());
        assert!(slope_per_min(&[(1.0, 2.0); 20]).is_none());
    }
}
