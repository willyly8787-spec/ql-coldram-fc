//! 累計計數器轉每秒速率，以及 CPU 使用率。

use crate::model::{Code, Reading, Reason};

/// 64 位元累計計數器差分。計數器倒退時回報 `CounterReset`，不產生負值。
#[derive(Default, Debug)]
pub struct Rate {
    prev: Option<u64>,
}

impl Rate {
    pub fn step(&mut self, now: u64, dt_s: Option<f64>) -> Reading {
        let prev = self.prev.replace(now);
        let (Some(prev), Some(dt)) = (prev, dt_s.filter(|d| *d > 0.0)) else {
            return Err(Code::WarmingUp.into());
        };
        match now.checked_sub(prev) {
            Some(d) => Ok(d as f64 / dt),
            None => Err(Code::CounterReset.into()),
        }
    }
    pub fn reset(&mut self) {
        self.prev = None;
    }
}

/// 把會繞回的 32 位元計數器（PageFaultCount 是 DWORD）展開成 64 位元。
/// 前提是兩次讀取之間少於 2^32 次，每秒採樣一次時成立。
#[derive(Default, Debug)]
pub struct Unwrap32 {
    last: Option<u32>,
    total: u64,
}

impl Unwrap32 {
    pub fn step(&mut self, now: u32) -> u64 {
        if let Some(last) = self.last {
            self.total += u64::from(now.wrapping_sub(last));
        }
        self.last = Some(now);
        self.total
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// 以 100ns 計的行程 CPU 時間換算成百分比，全部邏輯處理器為 100%。
pub fn process_cpu_pct(rate_100ns_per_s: Reading, logical_cpus: u32) -> Reading {
    if logical_cpus == 0 {
        return Err(Reason::new(Code::ApiError, "無法取得邏輯處理器數"));
    }
    rate_100ns_per_s.map(|r| r / 1e7 / f64::from(logical_cpus) * 100.0)
}

/// GetSystemTimes 差分；kernel 時間已包含 idle。
#[derive(Default, Debug)]
pub struct SystemCpu {
    prev: Option<(u64, u64, u64)>,
}

impl SystemCpu {
    pub fn step(&mut self, idle: u64, kernel: u64, user: u64) -> Reading {
        let Some((i0, k0, u0)) = self.prev.replace((idle, kernel, user)) else {
            return Err(Code::WarmingUp.into());
        };
        let (Some(di), Some(dk), Some(du)) = (idle.checked_sub(i0), kernel.checked_sub(k0), user.checked_sub(u0))
        else {
            return Err(Code::CounterReset.into());
        };
        let total = dk + du;
        if total == 0 {
            return Err(Reason::new(Code::ApiError, "系統時間沒有前進"));
        }
        Ok((total.saturating_sub(di)) as f64 / total as f64 * 100.0)
    }
}

/// 延遲只在該秒確實有 I/O 時才有意義；PDH 在沒有 I/O 時會回報 0。
pub fn latency_ms(avg_seconds: Reading, ops_per_s: &Reading) -> Reading {
    match ops_per_s {
        Ok(n) if *n > 0.0 => avg_seconds.map(|s| s * 1000.0),
        Ok(_) => Err(Code::NoIoInInterval.into()),
        Err(e) => Err(e.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_basic_and_reset() {
        let mut r = Rate::default();
        assert_eq!(r.step(100, None).unwrap_err().code, Code::WarmingUp);
        assert_eq!(r.step(300, Some(2.0)).unwrap(), 100.0);
        assert_eq!(r.step(300, Some(1.0)).unwrap(), 0.0);
        assert_eq!(r.step(10, Some(1.0)).unwrap_err().code, Code::CounterReset);
        assert_eq!(r.step(20, Some(1.0)).unwrap(), 10.0);
    }

    #[test]
    fn page_fault_count_wraps_at_32_bits() {
        let mut u = Unwrap32::default();
        let mut r = Rate::default();
        let _ = r.step(u.step(u32::MAX - 10), Some(1.0));
        assert_eq!(r.step(u.step(9), Some(1.0)).unwrap(), 20.0);
    }

    #[test]
    fn cpu_percent() {
        // 一個核心滿載一秒 = 1e7 個 100ns；16 個邏輯處理器時是 6.25%
        assert_eq!(process_cpu_pct(Ok(1e7), 16).unwrap(), 6.25);
        assert!(process_cpu_pct(Ok(1e7), 0).is_err());
        let mut s = SystemCpu::default();
        assert!(s.step(0, 0, 0).is_err());
        // kernel 100（含 idle 75）+ user 0 => 忙碌 25%
        assert_eq!(s.step(75, 100, 0).unwrap(), 25.0);
        assert_eq!(s.step(75, 100, 0).unwrap_err().code, Code::ApiError);
    }

    #[test]
    fn zero_latency_without_io_is_not_reported_as_zero() {
        assert_eq!(latency_ms(Ok(0.0), &Ok(0.0)).unwrap_err().code, Code::NoIoInInterval);
        assert_eq!(latency_ms(Ok(0.0005), &Ok(12.0)).unwrap(), 0.5);
        assert!(latency_ms(Ok(0.1), &Err(Code::CounterMissing.into())).is_err());
    }
}
