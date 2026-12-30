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
