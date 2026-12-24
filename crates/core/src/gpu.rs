//! 解析 GPU 效能計數器的實例名稱並彙總。
//!
//! 實例名稱範例：
//! - `pid_1234_luid_0x00000000_0x0000C85A_phys_0`
//! - `pid_1234_luid_0x00000000_0x0000C85A_phys_0_eng_3_engtype_3D`

use crate::model::{Code, Reading, Reason};
use std::collections::HashMap;

pub fn instance_pid(name: &str) -> Option<u32> {
    name.strip_prefix("pid_")?.split('_').next()?.parse().ok()
}

/// 去掉 pid 與引擎類型，留下「哪張卡的哪個引擎」。
fn engine_node(name: &str) -> Option<&str> {
    let start = name.find("luid_")?;
    let end = name.find("_engtype_").unwrap_or(name.len());
    name.get(start..end)
}

/// 某個行程所有實例的總和；沒有實例時回報 `InstanceNotFound`，不當成 0。
pub fn sum_for_pid(items: &[(String, f64)], pid: u32) -> Reading {
    let mut found = false;
    let mut total = 0.0;
    for (n, v) in items {
        if instance_pid(n) == Some(pid) {
            found = true;
            total += v;
        }
    }
    if found {
        Ok(total)
    } else {
        Err(Reason::new(Code::InstanceNotFound, "沒有此行程的 GPU 計數器"))
    }
}

pub fn sum_all(items: &[(String, f64)]) -> Reading {
    if items.is_empty() {
        return Err(Reason::new(Code::InstanceNotFound, "沒有 GPU 計數器實例"));
    }
    Ok(items.iter().map(|(_, v)| v).sum())
}

/// 使用率：同一引擎加總後，取最忙的引擎。`pid` 為 None 時計算整個系統。
pub fn busiest_engine(items: &[(String, f64)], pid: Option<u32>) -> Reading {
    let mut by_node: HashMap<&str, f64> = HashMap::new();
    for (n, v) in items {
        if pid.is_some() && instance_pid(n) != pid {
            continue;
        }
        if let Some(node) = engine_node(n) {
            *by_node.entry(node).or_default() += v;
        }
    }
    by_node.into_values().reduce(f64::max).ok_or_else(|| Reason::new(Code::InstanceNotFound, "沒有 GPU 引擎計數器"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<(String, f64)> {
        [
            ("pid_10_luid_0x0_0xC85A_phys_0_eng_0_engtype_3D", 60.0),
            ("pid_10_luid_0x0_0xC85A_phys_0_eng_3_engtype_Copy", 5.0),
            ("pid_20_luid_0x0_0xC85A_phys_0_eng_0_engtype_3D", 15.0),
            ("pid_20_luid_0x0_0xAAAA_phys_0_eng_0_engtype_VideoDecode", 70.0),
        ]
        .map(|(n, v)| (n.to_string(), v))
        .to_vec()
    }

    #[test]
    fn parses_pid_exactly() {
        assert_eq!(instance_pid("pid_1234_luid_0x0_0x1_phys_0"), Some(1234));
        assert_eq!(instance_pid("luid_0x0_0x1_phys_0"), None);
        assert_eq!(instance_pid("pid_x"), None);
    }

    #[test]
    fn utilization_takes_busiest_engine() {
        assert_eq!(busiest_engine(&items(), Some(10)).unwrap(), 60.0);
        assert_eq!(busiest_engine(&items(), None).unwrap(), 75.0);
        assert_eq!(busiest_engine(&items(), Some(99)).unwrap_err().code, Code::InstanceNotFound);
    }

    #[test]
    fn missing_pid_is_not_zero() {
        // pid 1 不可誤中 pid_10
        assert!(sum_for_pid(&items(), 1).is_err());
        assert_eq!(sum_for_pid(&items(), 10).unwrap(), 65.0);
        assert!(sum_all(&[]).is_err());
    }
}
