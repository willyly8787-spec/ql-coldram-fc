//! 以 RegisterHotKey 註冊 Ctrl+Alt+數字。這是系統廣播機制，不掛勾鍵盤，也不接觸遊戲行程。

use std::sync::mpsc::Sender;
use std::time::Instant;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// 在獨立執行緒註冊並等待。註冊失敗的按鍵回傳給呼叫端顯示。
pub fn spawn<T: Send + 'static>(keys: Vec<u8>, tx: Sender<T>, make: fn(u8, Instant) -> T) -> Vec<(u8, u32)> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut failed = Vec::new();
        for k in keys {
            // SAFETY: hwnd 為空值代表訊息送到本執行緒；虛擬鍵碼 '1' 到 '9' 等於其 ASCII 值。
            let ok = unsafe {
                RegisterHotKey(
                    std::ptr::null_mut(),
                    i32::from(k),
                    MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    u32::from(b'0' + k),
                )
            };
            if ok == 0 {
                // SAFETY: 無參數。
                failed.push((k, unsafe { GetLastError() }));
            }
        }
        let _ = ready_tx.send(failed);
        let mut m = MSG::default();
        // SAFETY: m 為有效輸出指標；熱鍵在執行緒結束時由系統自動解除。
        while unsafe { GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) } > 0 {
            if m.message == WM_HOTKEY && tx.send(make(m.wParam as u8, Instant::now())).is_err() {
                break;
            }
        }
    });
    ready_rx.recv().unwrap_or_default()
}
