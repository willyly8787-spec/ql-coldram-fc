//! 找出遊戲所在的實體磁碟。只以 0 存取權開啟磁碟區，僅能查詢中繼資料，不能讀寫內容。

use super::{last_error, wide};
use ql_coldram_core::model::{Code, Reading, Reason};
use std::mem::size_of;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Ioctl::*;
use windows_sys::Win32::System::IO::DeviceIoControl;

struct Device(HANDLE);

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: 只關閉一次。
        unsafe { CloseHandle(self.0) };
    }
}

impl Device {
    fn open(path: &[u16]) -> Result<Device, Reason> {
        // SAFETY: path 以 NUL 結尾；存取權為 0，依文件只能查詢裝置屬性。
        let h = unsafe {
            CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut())
        };
        if h == INVALID_HANDLE_VALUE {
            Err(last_error("CreateFileW"))
        } else {
            Ok(Device(h))
        }
    }
}

/// 由檔案路徑或 `D:` 找出實體磁碟編號，以及是否為固態。
pub fn locate(path: &str) -> Result<(u32, Option<bool>), Reason> {
    let mut root = vec![0u16; 1024];
    let p = if path.len() == 2 && path.ends_with(':') { format!("{path}\\") } else { path.to_string() };
    // SAFETY: 緩衝區長度正確，字串以 NUL 結尾。
    if unsafe { GetVolumePathNameW(wide(&p).as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
        return Err(last_error("GetVolumePathNameW"));
    }
    let mut vol = vec![0u16; 64];
    // SAFETY: 文件建議至少 50 個字元。
    if unsafe { GetVolumeNameForVolumeMountPointW(root.as_ptr(), vol.as_mut_ptr(), vol.len() as u32) } == 0 {
        return Err(last_error("GetVolumeNameForVolumeMountPointW"));
    }
    // 去掉結尾反斜線，才會開啟磁碟區而不是根目錄
    let end = vol.iter().position(|c| *c == 0).unwrap_or(0);
    if end > 0 && vol[end - 1] == u16::from(b'\\') {
        vol[end - 1] = 0;
    }
    let dev = Device::open(&vol)?;

    // 跨多顆磁碟的磁碟區會回傳多筆，預留 32 筆
    let mut buf = [0u64; 128];
    let mut n = 0u32;
    // SAFETY: 輸出緩衝區大小正確且對齊 8 位元組。
    let ok = unsafe {
        DeviceIoControl(
            dev.0,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            null(),
            0,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
            &mut n,
            null_mut(),
        )
    };
    if ok == 0 || (n as usize) < size_of::<VOLUME_DISK_EXTENTS>() {
        return Err(last_error("IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS"));
    }
    // SAFETY: 核心已寫入至少一筆 VOLUME_DISK_EXTENTS。
    let ext = unsafe { &*buf.as_ptr().cast::<VOLUME_DISK_EXTENTS>() };
    if ext.NumberOfDiskExtents != 1 {
        return Err(Reason::new(
            Code::NotSupported,
            format!("磁碟區分布在 {} 個區段，無法對應單一磁碟", ext.NumberOfDiskExtents),
        ));
    }
    let disk = ext.Extents[0].DiskNumber;
    Ok((disk, is_ssd(disk)))
}

fn is_ssd(disk: u32) -> Option<bool> {
    let dev = Device::open(&wide(&format!("\\\\.\\PhysicalDrive{disk}"))).ok()?;
    let q = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut d = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut n = 0u32;
    // SAFETY: 輸入與輸出結構大小皆正確。
    let ok = unsafe {
        DeviceIoControl(
            dev.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const q).cast(),
            size_of_val(&q) as u32,
            (&raw mut d).cast(),
            size_of_val(&d) as u32,
            &mut n,
            null_mut(),
        )
    };
    (ok != 0 && n as usize >= size_of_val(&d)).then_some(!d.IncursSeekPenalty)
}

/// PhysicalDisk 的實例名稱格式為 `0 C: D:`，以磁碟編號比對。
pub fn pick(items: Result<Vec<(String, f64)>, Reason>, disk: &Result<u32, Reason>) -> Reading {
    let n = disk.clone()?;
    let num = n.to_string();
    items?
        .iter()
        .find(|(name, _)| name.split(' ').next() == Some(num.as_str()))
        .map(|i| i.1)
        .ok_or_else(|| Reason::new(Code::InstanceNotFound, format!("沒有實體磁碟 {n} 的計數器")))
}
