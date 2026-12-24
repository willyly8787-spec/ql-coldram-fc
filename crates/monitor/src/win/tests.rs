//! 需要 Windows（或 Wine）才能執行的測試。只觀察測試程式自己。

use super::*;
use ql_coldram_core::metrics::M;
use std::time::Duration;

fn own_exe() -> String {
    std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn server_is_not_reported_as_windows_11() {
    assert_eq!(system::os_name(10, 0, 26100, true), "Windows Server");
    assert_eq!(system::os_name(10, 0, 26100, false), "Windows 11");
    assert_eq!(system::os_name(10, 0, 19045, false), "Windows 10.0");
}

#[test]
fn system_values_are_plausible() {
    let p = system::performance().unwrap();
    assert!(p.total > 256 << 20);
    assert!(p.available <= p.total);
    assert!(p.commit <= p.commit_limit);
    assert!(system::logical_cpus() > 0);
}

#[test]
fn lists_own_process_and_threads() {
    let me = std::process::id();
    assert!(process::list().unwrap().iter().any(|e| e.pid == me && !e.exe.is_empty()));
    assert!(!process::threads_of(me).is_empty());
}

#[test]
fn missing_process_is_an_error_not_a_zero() {
    // PID 必為 4 的倍數，此值不存在
    assert!(Process::open(0xFFFF_FFF0).is_err());
    let mut c = Collector::new(false);
    c.attach("t", "none.exe", 0xFFFF_FFF0, true, "");
    let r = c.sample().readings;
    for m in [M::ProcWs, M::ProcPrivateBytes, M::ProcCpu, M::ProcRead] {
        assert!(r.get(m).is_err());
    }
    assert!(!c.target_alive());
}

#[test]
fn working_set_follows_touched_memory() {
    let p = Process::open(std::process::id()).unwrap();
    let before = p.memory().unwrap().working_set;
    let n = 64usize << 20;
    let mut v = vec![0u8; n];
    for i in (0..n).step_by(4096) {
        v[i] = 1;
    }
    let grown = p.memory().unwrap().working_set - before;
    std::hint::black_box(&v);
    assert!((60 << 20..80 << 20).contains(&grown), "增加 {grown} 位元組");
}

#[test]
fn cpu_usage_of_one_busy_thread() {
    let mut c = Collector::new(false);
    c.attach("t", &own_exe(), std::process::id(), true, "");
    let first = c.sample().readings;
    assert_eq!(first.get(M::ProcCpu).as_ref().unwrap_err().code, Code::WarmingUp);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(1) {
        std::hint::spin_loop();
    }
    // 其他測試可能同時執行，所以只檢查下限與上限
    let v = c.sample().readings.value(M::ProcCpu).unwrap();
    let one = 100.0 / f64::from(system::logical_cpus());
    assert!(v > one * 0.7 && v <= 105.0, "量到 {v}%，單核心為 {one}%");
}

#[test]
fn no_handle_mode_never_opens_process() {
    let mut c = Collector::new(false);
    let g = c.attach("t", &own_exe(), std::process::id(), false, "");
    assert!(g.handle_access.starts_with("none"));
    assert!(c.target_alive());
    let r = c.sample().readings;
    assert!(r.get(M::ProcCpu).is_err());
    // 兩邊同為 PDH 時不可提供對照值，否則會得到假的一致
    assert_eq!(r.get(M::ChkPdhWs).as_ref().unwrap_err().code, Code::NotSupported);
    assert_eq!(r.get(M::ChkPdhPrivateBytes).as_ref().unwrap_err().code, Code::NotSupported);

    // 行程編號相同但名稱不同，代表編號已被其他程式使用
    c.attach("t", "FC26.exe", std::process::id(), false, "");
    assert!(!c.target_alive());
}

/// 模擬控制代碼缺少部分權限：不可誤判為執行中，也不可當成 0。
#[test]
fn stripped_handle_rights_are_detected() {
    use windows_sys::Win32::System::Threading::*;
    let me = std::process::id();
    let no_wait = Process::open_with(me, PROCESS_QUERY_LIMITED_INFORMATION).unwrap();
    assert_eq!(no_wait.exited(), None);
    assert!(no_wait.memory().is_ok());
    let no_query = Process::open_with(me, PROCESS_SYNCHRONIZE).unwrap();
    assert_eq!(no_query.exited(), Some(false));
    assert!(no_query.memory().is_err() && no_query.cpu_100ns().is_err());
}

#[test]
fn disk_instance_matches_whole_number() {
    let items = || Ok(vec![("10 D:".to_string(), 9.0), ("1 C: E:".to_string(), 5.0), ("_Total".to_string(), 14.0)]);
    assert_eq!(disk::pick(items(), &Ok(1)).unwrap(), 5.0);
    assert_eq!(disk::pick(items(), &Ok(0)).unwrap_err().code, Code::InstanceNotFound);
}

#[test]
fn pdh_reads_a_real_counter_and_reports_missing_ones() {
    let mut p = Pdh::open();
    let up = p.add("\\System\\System Up Time");
    let none = p.add("\\No Such Object\\No Such Counter");
    p.collect();
    assert!(p.value(&up).unwrap() > 0.0);
    assert_eq!(p.value(&none).unwrap_err().code, Code::CounterMissing);
    assert_eq!(p.array(&none).unwrap_err().code, Code::CounterMissing);
}
