//! 自我測試專用：對本程式自己建立的暫存檔產生已知數量的硬錯誤。

use std::fs::{File, OpenOptions};
use std::io::{Error, Result, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::null;
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_FLAG_WRITE_THROUGH};
use windows_sys::Win32::System::Memory::*;

const PAGE: usize = 4096;
const CHUNK: usize = 1 << 20;

/// 不經系統快取寫入 `mb` MiB，再以記憶體對應逐頁讀回。內容不在記憶體，所以必須讀磁碟。
pub fn fault_in_uncached(path: &Path, mb: usize) -> Result<()> {
    let mut raw = vec![0x5Au8; CHUNK + PAGE];
    // 不經快取寫入時，緩衝區位址必須對齊磁區
    let start = raw.as_ptr().align_offset(PAGE);
    let chunk = &mut raw[start..start + CHUNK];
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH)
        .open(path)?;
    for i in 0..mb {
        chunk[0] = i as u8;
        f.write_all(chunk)?;
    }
    drop(f);

    let f = File::open(path)?;
    let len = mb * CHUNK;
    // SAFETY: 檔案控制代碼在整個區塊內有效；檢視只讀取 len 位元組，且在結束前解除對應。
    unsafe {
        let map = CreateFileMappingW(f.as_raw_handle(), null(), PAGE_READONLY, 0, 0, null());
        if map.is_null() {
            return Err(Error::last_os_error());
        }
        let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, len);
        let r = if view.Value.is_null() {
            Err(Error::last_os_error())
        } else {
            for i in (0..len).step_by(PAGE) {
                std::hint::black_box(view.Value.cast::<u8>().add(i).read_volatile());
            }
            UnmapViewOfFile(view);
            Ok(())
        };
        CloseHandle(map);
        r
    }
}
