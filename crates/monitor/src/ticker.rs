//! 固定節拍。以起點加整數倍計算下一次時刻，誤差不會累積。

use std::time::{Duration, Instant};

pub struct Ticker {
    start: Instant,
    interval: Duration,
    /// 下一次要執行的格數
    next: u32,
}

impl Ticker {
    pub fn new(start: Instant, interval: Duration) -> Ticker {
        Ticker { start, interval, next: 0 }
    }

    pub fn deadline(&self) -> Instant {
        self.start + self.interval * self.next
    }

    /// 完成一次採樣後呼叫，回傳因耗時過長而跳過的格數。
    /// 跳過而不補採，因為補採得到的時間戳記會與實際不符。
    pub fn advance(&mut self, now: Instant) -> u64 {
        let due = now.saturating_duration_since(self.start).as_nanos() / self.interval.as_nanos();
        let want = self.next + 1;
        self.next = want.max(due as u32);
        // 剛好晚於某一格時直接執行該格，只計算真正錯過的
        u64::from(self.next - want)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_drift_and_counts_missed() {
        let s = Instant::now();
        let sec = Duration::from_secs(1);
        let mut t = Ticker::new(s, sec);
        assert_eq!(t.deadline(), s);
        // 每次都晚 30ms 完成，下一次仍在整秒
        assert_eq!(t.advance(s + Duration::from_millis(30)), 0);
        assert_eq!(t.deadline(), s + sec);
        assert_eq!(t.advance(s + Duration::from_millis(1030)), 0);
        assert_eq!(t.deadline(), s + sec * 2);
        // 第 2 格拖到 5.2 秒才完成：第 3、4 格錯過，立即執行第 5 格
        assert_eq!(t.advance(s + Duration::from_millis(5200)), 2);
        assert_eq!(t.deadline(), s + sec * 5);
    }
}
