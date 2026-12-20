#![allow(unsafe_code)]

use std::path::Path;

use noteon::sync::Controller;
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::{Shell::*, WindowsAndMessaging::*};
use windows::core::{PCWSTR, w};

const TRAY_EVENT: u32 = WM_APP + 1;
const OPEN: u32 = WM_APP + 2;
const EXIT: u32 = WM_APP + 3;

fn window_class(workspace: &Path) -> Vec<u16> {
    let name = Sha256::digest(workspace.to_string_lossy().to_lowercase().as_bytes());
    format!("NoteonSync-{}", hex::encode(&name[..12]))
        .encode_utf16()
        .chain([0])
        .collect()
}

pub struct Instance(HANDLE);

impl Instance {
    #[allow(dead_code)]
    pub fn acquire(workspace: &Path) -> windows::core::Result<Option<Self>> {
        Self::acquire_with_wait(workspace, std::time::Duration::ZERO)
    }

    pub fn acquire_with_wait(
        workspace: &Path,
        wait: std::time::Duration,
    ) -> windows::core::Result<Option<Self>> {
        let name: Vec<_> = "Local\\"
            .encode_utf16()
            .chain(window_class(workspace))
            .collect();
        let deadline = std::time::Instant::now() + wait;
        loop {
            unsafe {
                let mutex = CreateMutexW(None, false, PCWSTR(name.as_ptr()))?;
                if GetLastError() != ERROR_ALREADY_EXISTS {
                    return Ok(Some(Self(mutex)));
                }
                let _ = CloseHandle(mutex);
            }
            if std::time::Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: TRAY_EVENT,
        ..Default::default()
    };
    // Icons loaded from a resource by LoadIconW are shared with the module.
    data.hIcon = unsafe { LoadIconW(GetModuleHandleW(None).ok().map(Into::into), PCWSTR(1 as _)) }
        .unwrap_or_else(|_| unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default());
    for (target, unit) in data
        .szTip
        .iter_mut()
        .zip("Noteon · Background sync".encode_utf16())
    {
        *target = unit;
    }
    data
}

pub fn reopen(workspace: &Path) -> bool {
    let class = window_class(workspace);
    unsafe {
        FindWindowW(PCWSTR(class.as_ptr()), None)
            .and_then(|hwnd| PostMessageW(Some(hwnd), OPEN, WPARAM(0), LPARAM(0)))
            .is_ok()
    }
}

pub fn run(workspace: &Path, paired: bool) -> Result<bool, Box<dyn std::error::Error>> {
    let class = window_class(workspace);
    let name = PCWSTR(class.as_ptr());
    let module = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
    let entry = WNDCLASSW {
        hInstance: module,
        lpszClassName: name,
        lpfnWndProc: Some(window_proc),
        ..Default::default()
    };
    unsafe {
        if RegisterClassW(&entry) == 0 {
            return Err(windows::core::Error::from_thread().into());
        }
        let result = tray_loop(workspace, paired, name, module);
        let _ = UnregisterClassW(name, Some(module));
        result
    }
}

unsafe fn tray_loop(
    workspace: &Path,
    paired: bool,
    name: PCWSTR,
    module: HINSTANCE,
) -> Result<bool, Box<dyn std::error::Error>> {
    let host = paired
        .then(|| Controller::start_background_host(workspace.to_path_buf()))
        .transpose()?;
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            name,
            w!("Noteon Background Sync"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module),
            None,
        )?
    };
    let icon = icon_data(hwnd);
    if !unsafe { Shell_NotifyIconW(NIM_ADD, &icon) }.as_bool() {
        let _ = unsafe { DestroyWindow(hwnd) };
        return Err(std::io::Error::other("Could not add the background sync tray icon.").into());
    }
    let mut message = MSG::default();
    let reopen = loop {
        let received = unsafe { GetMessageW(&mut message, None, 0, 0) }.0;
        if received <= 0 || (message.hwnd == hwnd && message.message == EXIT) {
            break false;
        }
        if message.hwnd == hwnd && message.message == OPEN {
            break true;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon);
        let _ = DestroyWindow(hwnd);
    }
    drop(host);
    Ok(reopen)
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        TRAY_EVENT if lparam.0 as u32 == WM_LBUTTONUP => {
            let _ = unsafe { PostMessageW(Some(hwnd), OPEN, WPARAM(0), LPARAM(0)) };
        }
        TRAY_EVENT if lparam.0 as u32 == WM_RBUTTONUP => unsafe {
            if let Ok(menu) = CreatePopupMenu() {
                let mut point = POINT::default();
                let _ = GetCursorPos(&mut point);
                let _ = AppendMenuW(menu, MF_STRING, OPEN as usize, w!("Open Noteon"));
                let _ = AppendMenuW(menu, MF_STRING, EXIT as usize, w!("Stop sync and exit"));
                let _ = SetForegroundWindow(hwnd);
                let command = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                    point.x,
                    point.y,
                    Some(0),
                    hwnd,
                    None,
                )
                .0 as u32;
                let _ = DestroyMenu(menu);
                let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                if command == OPEN || command == EXIT {
                    let _ = PostMessageW(Some(hwnd), command, WPARAM(0), LPARAM(0));
                }
            }
        },
        WM_CLOSE | WM_ENDSESSION => {
            let _ = unsafe { PostMessageW(Some(hwnd), EXIT, WPARAM(0), LPARAM(0)) };
        }
        _ => {
            if message == unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) } {
                if !unsafe { Shell_NotifyIconW(NIM_ADD, &icon_data(hwnd)) }.as_bool() {
                    let _ = unsafe { PostMessageW(Some(hwnd), OPEN, WPARAM(0), LPARAM(0)) };
                }
                return LRESULT(0);
            }
            return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
        }
    }
    LRESULT(0)
}
