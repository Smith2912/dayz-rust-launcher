//! Windows integration for this launcher's own eframe window.
use super::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        FlashWindowEx, SetForegroundWindow, ShowWindow, FLASHWINFO, FLASHW_ALL, FLASHW_TIMERNOFG,
        SW_HIDE, SW_RESTORE,
    },
};
pub(super) struct Desktop {
    hwnd: Option<isize>,
    tray: Option<tray_icon::TrayIcon>,
}
impl Desktop {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let hwnd = cc.window_handle().ok().and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
            _ => None,
        });
        Self { hwnd, tray: None }
    }
    pub fn restore_and_focus(&self) {
        if let Some(handle) = self.hwnd {
            unsafe {
                let _ = ShowWindow(HWND(handle), SW_RESTORE);
                let _ = SetForegroundWindow(HWND(handle));
            }
        }
    }
    pub fn alert_slot_open(&self, focus: bool) {
        #[link(name = "user32")]
        extern "system" {
            fn MessageBeep(u_type: u32) -> i32;
        }
        unsafe {
            let _ = MessageBeep(0x0000_0040);
        }
        if let Some(handle) = self.hwnd {
            let info = FLASHWINFO {
                cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
                hwnd: HWND(handle),
                dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
                uCount: 5,
                dwTimeout: 0,
            };
            unsafe {
                let _ = FlashWindowEx(&info);
                if focus {
                    let _ = ShowWindow(HWND(handle), SW_RESTORE);
                    let _ = SetForegroundWindow(HWND(handle));
                }
            }
        }
    }
    pub fn minimize(&mut self, ctx: &egui::Context, to_tray: bool) {
        if let (true, Some(handle)) = (to_tray, self.hwnd) {
            if self.tray.is_none() {
                let pixels = crate::launcher_icon(16).rgba;
                self.tray = tray_icon::Icon::from_rgba(pixels, 16, 16)
                    .ok()
                    .and_then(|icon| {
                        tray_icon::TrayIconBuilder::new()
                            .with_tooltip("DayZ Launcher")
                            .with_icon(icon)
                            .build()
                            .ok()
                    });
                let context = ctx.clone();
                tray_icon::TrayIconEvent::set_event_handler(Some(move |event| {
                    if matches!(
                        event,
                        tray_icon::TrayIconEvent::Click { .. }
                            | tray_icon::TrayIconEvent::DoubleClick { .. }
                    ) {
                        // Events are delivered on the launcher's Windows message loop.
                        unsafe {
                            let _ = ShowWindow(HWND(handle), SW_RESTORE);
                            let _ = SetForegroundWindow(HWND(handle));
                        }
                        context.request_repaint();
                    }
                }));
            }
            if self.tray.is_some() {
                unsafe {
                    let _ = ShowWindow(HWND(handle), SW_HIDE);
                }
                return;
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
}
pub(super) fn folder(title: &str, classic: bool) -> Option<std::path::PathBuf> {
    if !classic {
        return rfd::FileDialog::new().set_title(title).pick_folder();
    }
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{SHBrowseForFolderW, SHGetPathFromIDListW, BROWSEINFOW},
    };
    let heading = windows::core::HSTRING::from(title);
    let mut label = [0u16; 260];
    let info = BROWSEINFOW {
        lpszTitle: windows::core::PCWSTR(heading.as_ptr()),
        pszDisplayName: windows::core::PWSTR(label.as_mut_ptr()),
        ulFlags: 1,
        ..Default::default()
    };
    let mut buf = [0u16; 260];
    // Shell owns no references to the stack buffers after the modal dialog returns.
    unsafe {
        let pidl = SHBrowseForFolderW(&info);
        if pidl.is_null() {
            return None;
        }
        let ok = SHGetPathFromIDListW(pidl, &mut buf).as_bool();
        CoTaskMemFree(Some(pidl.cast()));
        if !ok {
            return None;
        }
    }
    let len = buf.iter().position(|c| *c == 0)?;
    Some(std::path::PathBuf::from(String::from_utf16_lossy(
        &buf[..len],
    )))
}
