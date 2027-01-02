//! Process memory probes for the Phase 0 benchmark report.

/// Returns `(working_set_bytes, peak_working_set_bytes)` for the current
/// process, or `None` when the platform probe is unavailable.
#[cfg(windows)]
pub fn process_memory_bytes() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if ok != 0 {
        Some((
            counters.WorkingSetSize as u64,
            counters.PeakWorkingSetSize as u64,
        ))
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn process_memory_bytes() -> Option<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let mut rss = None;
    let mut hwm = None;
    for line in status.lines() {
        if let Some(v) = line.strip_prefix("VmRSS:") {
            rss = v
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok())
                .map(|k| k * 1024);
        } else if let Some(v) = line.strip_prefix("VmHWM:") {
            hwm = v
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok())
                .map(|k| k * 1024);
        }
    }
    Some((rss.unwrap_or(0), hwm.unwrap_or(0)))
}

/// Resolve the metadata-scan I/O worker count from the typed scan profile, a
/// seek-penalty probe result for the root, and an optional env/debug override.
/// HDDs use a single reader to avoid seek thrash; SSD/unknown keeps the bounded
/// default (currently 2); explicit overrides always win for benchmarks.
pub fn resolve_scan_io_workers(
    scan_profile: &str,
    incurs_seek_penalty: Option<bool>,
    env_override: Option<usize>,
) -> usize {
    if let Some(n) = env_override.filter(|n| (1..=16).contains(n)) {
        return n;
    }
    match scan_profile.trim() {
        "hdd" => 1,
        "ssd" => crate::index::DEFAULT_SCAN_IO_WORKERS,
        _ => {
            if incurs_seek_penalty == Some(true) {
                1
            } else {
                crate::index::DEFAULT_SCAN_IO_WORKERS
            }
        }
    }
}

/// Probe whether the volume containing `path` reports a seek penalty
/// (`StorageDeviceSeekPenaltyProperty`). Returns `None` on non-Windows systems,
/// non-drive paths, or when the OS probe fails; callers treat unknown as SSD.
#[cfg(windows)]
pub fn path_incurs_seek_penalty(path: &std::path::Path) -> Option<bool> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR,
        IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_PROPERTY_QUERY,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let volume = format!("\\\\.\\{}:", (bytes[0] as char).to_ascii_uppercase());
    let wide: Vec<u16> = std::ffi::OsStr::new(&volume)
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe {
        let handle = CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return None;
        }
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut descriptor: DEVICE_SEEK_PENALTY_DESCRIPTOR = std::mem::zeroed();
        let mut returned: u32 = 0;
        let ok = DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &query as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            &mut descriptor as *mut _ as *mut core::ffi::c_void,
            std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        );
        CloseHandle(handle);
        if ok == 0 || returned < std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32 {
            None
        } else {
            Some(descriptor.IncursSeekPenalty != 0)
        }
    }
}

#[cfg(not(windows))]
pub fn path_incurs_seek_penalty(_path: &std::path::Path) -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_profile_resolution_prefers_explicit_then_hdd_then_default() {
        assert_eq!(resolve_scan_io_workers("hdd", Some(false), None), 1);
        assert_eq!(resolve_scan_io_workers("ssd", Some(true), None), 2);
        assert_eq!(resolve_scan_io_workers("auto", Some(true), None), 1);
        assert_eq!(resolve_scan_io_workers("auto", Some(false), None), 2);
        assert_eq!(resolve_scan_io_workers("auto", None, None), 2);
        assert_eq!(resolve_scan_io_workers("hdd", Some(true), Some(4)), 4);
        assert_eq!(resolve_scan_io_workers("hdd", Some(true), Some(0)), 1);
    }
}
