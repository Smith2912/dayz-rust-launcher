//! Single-instance guard and session-scoped Windows named-pipe IPC for
//! focusing the running launcher or forwarding validated `dayz://` links.
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_PIPE_CONNECTED, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_WRITE,
    FILE_SHARE_NONE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::CreateMutexW;

const MUTEX_NAME: &str = r"Local\DayZRustLauncher_SingleInstance_v1";
const MAX_IPC_BYTES: usize = 512;
const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
const PIPE_WAIT_BYTE: u32 = 0x0000_0000;

#[link(name = "kernel32")]
extern "system" {
    fn CreateNamedPipeW(
        lp_name: *const u16,
        dw_open_mode: u32,
        dw_pipe_mode: u32,
        n_max_instances: u32,
        n_out_buffer_size: u32,
        n_in_buffer_size: u32,
        n_default_time_out: u32,
        lp_security_attributes: *const c_void,
    ) -> isize;
    fn ConnectNamedPipe(h_named_pipe: isize, lp_overlapped: *mut c_void) -> i32;
    fn DisconnectNamedPipe(h_named_pipe: isize) -> i32;
    fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
    fn GetCurrentProcessId() -> u32;
    fn ProcessIdToSessionId(dw_process_id: u32, p_session_id: *mut u32) -> i32;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IpcCommand {
    Focus,
    Connect(crate::protocol::ConnectUri),
}

pub fn encode_command(cmd: &IpcCommand) -> Vec<u8> {
    match cmd {
        IpcCommand::Focus => b"FOCUS\n".to_vec(),
        IpcCommand::Connect(uri) => {
            if let Some(qp) = uri.query_port {
                format!("URI:dayz://connect/{}:{}/{qp}\n", uri.ip, uri.port).into_bytes()
            } else {
                format!("URI:dayz://connect/{}:{}\n", uri.ip, uri.port).into_bytes()
            }
        }
    }
}

pub fn decode_command(raw: &[u8]) -> Option<IpcCommand> {
    if raw.is_empty() || raw.len() > MAX_IPC_BYTES {
        return None;
    }
    let trimmed = raw
        .iter()
        .rposition(|b| !matches!(*b, b'\r' | b'\n'))
        .map(|end| &raw[..=end])?;
    if trimmed.iter().any(|b| b.is_ascii_control()) {
        return None;
    }
    let text = std::str::from_utf8(trimmed).ok()?;
    if text == "FOCUS" {
        return Some(IpcCommand::Focus);
    }
    let uri = text.strip_prefix("URI:")?;
    crate::protocol::parse_connect_uri(uri).map(IpcCommand::Connect)
}

fn to_wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn current_session_id() -> u32 {
    let mut sid: u32 = 0;
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut sid) };
    if ok != 0 {
        sid
    } else {
        0
    }
}

fn pipe_name_for_session() -> String {
    format!(r"\\.\pipe\DayZRustLauncher_IPC_v1_s{}", current_session_id())
}

pub struct InstanceGuard {
    mutex: isize,
    pipe_name: String,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if self.mutex != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(self.mutex));
            }
            self.mutex = 0;
        }
    }
}

pub enum AcquireResult {
    Primary(InstanceGuard),
    ForwardedToExisting,
    ExistingUnreachable,
}

fn send_to_pipe(pipe_name: &str, payload: &[u8]) -> bool {
    let wide = to_wide(pipe_name);
    for _ in 0..3 {
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        };
        if let Ok(h) = handle {
            if !h.is_invalid() && h != INVALID_HANDLE_VALUE {
                let mut written = 0u32;
                let ok = unsafe { WriteFile(h, Some(payload), Some(&mut written), None) }.is_ok();
                unsafe {
                    let _ = CloseHandle(h);
                }
                return ok && written as usize == payload.len();
            }
        }
        let _ = unsafe { WaitNamedPipeW(PCWSTR(wide.as_ptr()).0, 150) };
    }
    false
}

pub fn acquire(connect_uri: Option<&crate::protocol::ConnectUri>) -> AcquireResult {
    let mutex_wide = to_wide(MUTEX_NAME);
    let pipe_name = pipe_name_for_session();
    let mutex = match unsafe { CreateMutexW(None, false, PCWSTR(mutex_wide.as_ptr())) } {
        Ok(h) => h,
        Err(_) => return AcquireResult::ExistingUnreachable,
    };
    let already_exists =
        matches!(unsafe { GetLastError() }, Err(e) if e == ERROR_ALREADY_EXISTS.into());
    if already_exists {
        unsafe {
            let _ = CloseHandle(mutex);
        }
        let cmd = match connect_uri {
            Some(uri) => IpcCommand::Connect(uri.clone()),
            None => IpcCommand::Focus,
        };
        let payload = encode_command(&cmd);
        return if send_to_pipe(&pipe_name, &payload) {
            AcquireResult::ForwardedToExisting
        } else {
            AcquireResult::ExistingUnreachable
        };
    }
    AcquireResult::Primary(InstanceGuard {
        mutex: mutex.0,
        pipe_name,
    })
}

fn run_pipe_server(pipe_name: String, on_cmd: impl Fn(IpcCommand) + Send + 'static) {
    let wide = to_wide(&pipe_name);
    let raw = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_INBOUND,
            PIPE_WAIT_BYTE,
            1,
            0,
            1024,
            500,
            std::ptr::null(),
        )
    };
    if raw == INVALID_HANDLE_VALUE.0 || raw == 0 {
        tracing::warn!("Could not create single-instance IPC pipe");
        return;
    }
    let handle = HANDLE(raw);
    let mut buf = [0u8; MAX_IPC_BYTES + 1];
    loop {
        let connected = unsafe { ConnectNamedPipe(raw, std::ptr::null_mut()) };
        if connected == 0
            && !matches!(unsafe { GetLastError() }, Err(e) if e == ERROR_PIPE_CONNECTED.into())
        {
            break;
        }
        let mut read = 0u32;
        let ok = unsafe { ReadFile(handle, Some(&mut buf), Some(&mut read), None) }.is_ok();
        let _ = unsafe { DisconnectNamedPipe(raw) };
        if ok && read > 0 {
            if let Some(cmd) = decode_command(&buf[..read as usize]) {
                on_cmd(cmd);
            }
        }
    }
    unsafe {
        let _ = CloseHandle(handle);
    }
}

impl InstanceGuard {
    pub fn spawn_listener(&self, on_cmd: impl Fn(IpcCommand) + Send + 'static) {
        let pipe_name = self.pipe_name.clone();
        let _ = std::thread::Builder::new()
            .name("instance-ipc".into())
            .spawn(move || run_pipe_server(pipe_name, on_cmd));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn encodes_and_decodes_focus_and_connect_strictly() {
        assert_eq!(decode_command(&encode_command(&IpcCommand::Focus)), Some(IpcCommand::Focus));
        let uri = crate::protocol::parse_connect_uri("dayz://connect/192.0.2.10:2402/27017")
            .expect("valid uri");
        assert_eq!(
            decode_command(&encode_command(&IpcCommand::Connect(uri.clone()))),
            Some(IpcCommand::Connect(uri))
        );
        assert!(decode_command(b"").is_none());
        assert!(decode_command(&vec![b'A'; MAX_IPC_BYTES + 1]).is_none());
        assert!(decode_command(b"URI:dayz://connect/192.0.2.10:2302?password=secret\n").is_none());
        assert!(decode_command(b"URI:dayz://connect/192.0.2.10:2302 -mod=evil\n").is_none());
        assert!(decode_command(b"FOCUS\x00EXTRA\n").is_none());
    }

    #[test]
    fn named_pipe_round_trip() {
        let tid = format!("{:?}", std::thread::current().id())
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>();
        let pipe = format!(
            r"\\.\pipe\DayZRustLauncher_Test_{}_{}",
            std::process::id(),
            tid
        );
        let (tx, rx) = mpsc::channel();
        let srv_pipe = pipe.clone();
        let _handle = std::thread::spawn(move || {
            run_pipe_server(srv_pipe, move |cmd| {
                let _ = tx.send(cmd);
            });
        });
        std::thread::sleep(Duration::from_millis(40));
        assert!(send_to_pipe(&pipe, &encode_command(&IpcCommand::Focus)));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).expect("focus"),
            IpcCommand::Focus
        );
        let uri = crate::protocol::parse_connect_uri("dayz://connect/198.51.100.7:2302")
            .expect("valid uri");
        assert!(send_to_pipe(
            &pipe,
            &encode_command(&IpcCommand::Connect(uri.clone()))
        ));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).expect("connect"),
            IpcCommand::Connect(uri)
        );
    }
}
