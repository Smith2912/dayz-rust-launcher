//! Direct Win32 process enumeration, elevation checks, command-line lookup,
//! working-set query, and wait-on-exit primitives. Replaces `sysinfo`.
use std::ffi::c_void;
use windows::Win32::{
    Foundation::{CloseHandle, ERROR_ACCESS_DENIED, HANDLE, WAIT_OBJECT_0},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::{
            GetCurrentProcess, GetCurrentThread, OpenProcess, SetThreadPriority,
            WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, THREAD_PRIORITY_BELOW_NORMAL,
        },
    },
};

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && self.0 .0 != 0 {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(
        process_handle: isize,
        process_information_class: u32,
        process_information: *mut c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;

fn utf16_name_eq_ascii_ignore_case(raw: &[u16], target: &str) -> bool {
    let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    let name = &raw[..len];
    let target_bytes = target.as_bytes();
    if name.len() != target_bytes.len() {
        return false;
    }
    name.iter()
        .zip(target_bytes.iter())
        .all(|(&w, &b)| w < 128 && (w as u8).eq_ignore_ascii_case(&b))
}

fn for_each_process(mut f: impl FnMut(u32, &[u16])) {
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return;
    };
    let _guard = OwnedHandle(snap);
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap, &mut entry) }.is_err() {
        return;
    }
    loop {
        f(entry.th32ProcessID, &entry.szExeFile);
        if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
            break;
        }
    }
}

/// Returns `true` if at least one `steam.exe` process exists and every instance
/// denied `PROCESS_QUERY_LIMITED_INFORMATION` with `ERROR_ACCESS_DENIED`.
pub fn steam_all_elevated() -> bool {
    let mut found = false;
    let mut all_elevated = true;
    for_each_process(|pid, name| {
        if !all_elevated {
            return;
        }
        if utf16_name_eq_ascii_ignore_case(name, "steam.exe") {
            found = true;
            if !process_is_elevated(pid) {
                all_elevated = false;
            }
        }
    });
    found && all_elevated
}

fn process_is_elevated(pid: u32) -> bool {
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) => {
            let _guard = OwnedHandle(h);
            false
        }
        Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
    }
}

fn process_cmdline_lower(pid: u32) -> Option<String> {
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let _guard = OwnedHandle(h);
    let mut buf = vec![0u64; 1024]; // 8 KiB aligned buffer
    let mut needed = 0u32;
    let status = unsafe {
        NtQueryInformationProcess(
            h.0,
            PROCESS_COMMAND_LINE_INFORMATION,
            buf.as_mut_ptr().cast(),
            (buf.len() * 8) as u32,
            &mut needed,
        )
    };
    if status < 0 && needed > 0 && needed <= 128 * 1024 {
        buf.resize((needed as usize).div_ceil(8), 0);
        let retry = unsafe {
            NtQueryInformationProcess(
                h.0,
                PROCESS_COMMAND_LINE_INFORMATION,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut needed,
            )
        };
        if retry < 0 {
            return None;
        }
    } else if status < 0 {
        return None;
    }
    let us = unsafe { buf.as_ptr().cast::<UnicodeString>().read_unaligned() };
    if us.buffer.is_null() || us.length == 0 {
        return Some(String::new());
    }
    let base = buf.as_ptr() as usize;
    let end = base + buf.len() * 8;
    let ptr = us.buffer as usize;
    let byte_len = us.length as usize;
    if ptr < base || ptr.checked_add(byte_len).is_none_or(|e| e > end) {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(us.buffer, byte_len / 2) };
    Some(String::from_utf16_lossy(slice).to_ascii_lowercase())
}

/// Find running processes matching `exe_name` (e.g. `DayZ_x64.exe`), excluding
/// dedicated servers (`-server`) and buldozer (`-buldozer`).
pub fn find_game_processes(exe_name: &str) -> Vec<u32> {
    let mut pids = Vec::new();
    for_each_process(|pid, name| {
        if !utf16_name_eq_ascii_ignore_case(name, exe_name) {
            return;
        }
        if let Some(cmd) = process_cmdline_lower(pid) {
            if cmd.contains("-server") || cmd.contains("-buldozer") {
                tracing::info!("ignoring pid {} (server/buldozer instance)", pid);
                return;
            }
        }
        pids.push(pid);
    });
    pids
}

/// Block efficiently until `pid` exits using `SYNCHRONIZE` + `WaitForSingleObject`.
/// Falls back to a 1s snapshot poll if the handle cannot be opened.
pub fn wait_for_process_exit(pid: u32, exe_name: &str) {
    if let Ok(h) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        let _guard = OwnedHandle(h);
        let res = unsafe { WaitForSingleObject(h, INFINITE) };
        if res == WAIT_OBJECT_0 {
            return;
        }
    }
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if !find_game_processes(exe_name).contains(&pid) {
            break;
        }
    }
}

/// Current process working set size in bytes.
pub fn working_set_bytes() -> Option<u64> {
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
    };
    if !ok.as_bool() {
        return None;
    }
    Some(counters.WorkingSetSize as u64)
}

/// Lower the calling thread's priority for background pre-warm tasks.
pub fn set_below_normal_priority() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_finds_self_and_working_set() {
        let me = std::process::id();
        let mut saw_self = false;
        for_each_process(|pid, _| {
            if pid == me {
                saw_self = true;
            }
        });
        assert!(saw_self);
        assert!(working_set_bytes().unwrap_or(0) > 0);
        // Smoke test game process scan and elevation query without panicking.
        let _ = find_game_processes(crate::locator::GAME_EXE_64);
        let _ = steam_all_elevated();
    }

    #[test]
    fn cmdline_reads_current_process() {
        let cmd = process_cmdline_lower(std::process::id()).unwrap();
        assert!(!cmd.is_empty());
    }
}
