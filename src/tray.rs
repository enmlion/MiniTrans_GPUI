#[cfg(target_os = "windows")]
mod windows_tray {
    use crate::selection;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{
        mem::size_of,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread,
    };
    use windows_sys::Win32::{
        Foundation::{GetLastError, HWND, LPARAM, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
                NOTIFYICON_VERSION, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW,
                DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW,
                GetCursorPos, GetMessageW, HWND_MESSAGE, MF_STRING, PostMessageW, PostQuitMessage,
                RegisterClassExW, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
                TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TrackPopupMenu, TranslateMessage,
                WM_APP, WM_CLOSE, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSEXW,
                WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    };

    const TRAY_MESSAGE: u32 = WM_APP + 71;
    const SINGLE_INSTANCE_MESSAGE: u32 = WM_APP + 72;
    const TRAY_COMMAND_TOGGLE: usize = 2;
    const TRAY_COMMAND_SETTINGS: usize = 3;
    const TRAY_COMMAND_QUIT: usize = 4;
    const TRAY_ICON_ID: u32 = 1;
    const CLASS_NAME: &[u16] = &[
        b'M' as u16,
        b'i' as u16,
        b'n' as u16,
        b'i' as u16,
        b'T' as u16,
        b'r' as u16,
        b'a' as u16,
        b'n' as u16,
        b's' as u16,
        b'T' as u16,
        b'r' as u16,
        b'a' as u16,
        b'y' as u16,
        0,
    ];
    const ICON_FILE: &[u8] = include_bytes!("../assets/tray-icon.ico");

    static QUITTING: AtomicBool = AtomicBool::new(false);
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    static SELECTION_ENABLED: AtomicBool = AtomicBool::new(true);
    static TRAY_WINDOW: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    static MAIN_WINDOW: std::sync::OnceLock<isize> = std::sync::OnceLock::new();

    pub(crate) fn is_quitting() -> bool {
        QUITTING.load(Ordering::Acquire)
    }

    pub(crate) fn is_installed() -> bool {
        INSTALLED.load(Ordering::Acquire)
    }

    pub(crate) fn hide(window: &gpui::Window) {
        if let Some(hwnd) = hwnd(window) {
            unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
    }

    pub(crate) fn install(window: &gpui::Window, enabled: bool) -> Result<(), String> {
        if TRAY_WINDOW.get().is_some() {
            return Ok(());
        }
        SELECTION_ENABLED.store(enabled, Ordering::Release);
        let main_hwnd = hwnd(window).ok_or_else(|| "无法获取主窗口句柄".to_owned())?;
        let main_hwnd_raw = main_hwnd as isize;
        let _ = MAIN_WINDOW.set(main_hwnd_raw);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("minitrans-tray".into())
            .spawn(move || tray_thread(main_hwnd_raw, ready_tx))
            .map_err(|error| format!("无法启动托盘线程：{error}"))?;
        ready_rx
            .recv()
            .map_err(|_| "托盘线程未返回初始化状态".to_owned())??;
        Ok(())
    }

    pub(crate) fn request_quit(main_hwnd: HWND) {
        if QUITTING.swap(true, Ordering::AcqRel) {
            return;
        }
        selection::shutdown();
        if let Some(tray_hwnd) = TRAY_WINDOW.get().copied() {
            unsafe { PostMessageW(tray_hwnd as HWND, WM_CLOSE, 0, 0) };
        }
        unsafe { PostMessageW(main_hwnd, WM_CLOSE, 0, 0) };
    }

    pub(crate) fn restore(main_hwnd: HWND) {
        unsafe {
            ShowWindow(main_hwnd, SW_RESTORE);
            ShowWindow(main_hwnd, SW_SHOW);
            SetForegroundWindow(main_hwnd);
        }
    }

    pub(crate) fn request_restore() {
        if let Some(tray_hwnd) = TRAY_WINDOW.get().copied() {
            unsafe { PostMessageW(tray_hwnd as HWND, SINGLE_INSTANCE_MESSAGE, 0, 0) };
        }
    }

    fn hwnd(window: &gpui::Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
            _ => None,
        }
    }

    fn tray_thread(main_hwnd_raw: isize, ready: mpsc::SyncSender<Result<(), String>>) {
        let main_hwnd = main_hwnd_raw as HWND;
        let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS_NAME.as_ptr(),
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&class) } == 0 {
            let error = unsafe { GetLastError() };
            if error != 1410 {
                let _ = ready.send(Err(format!("RegisterClassExW failed: {error}")));
                return;
            }
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS_NAME.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                instance,
                main_hwnd as *const _,
            )
        };
        if hwnd.is_null() {
            let _ = ready.send(Err("CreateWindowExW failed for tray message window".into()));
            return;
        }
        let Some(icon) = icon_handle() else {
            unsafe { DestroyWindow(hwnd) };
            let _ = ready.send(Err("无法从内嵌图标创建托盘图标".into()));
            return;
        };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY_MESSAGE,
            hIcon: icon,
            ..Default::default()
        };
        let tip: Vec<u16> = "MiniTrans".encode_utf16().chain([0]).collect();
        data.szTip[..tip.len()].copy_from_slice(&tip);
        if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
            unsafe {
                DestroyIcon(icon);
                DestroyWindow(hwnd)
            };
            let _ = ready.send(Err("Shell_NotifyIconW(NIM_ADD) failed".into()));
            return;
        }
        unsafe {
            data.Anonymous.uVersion = NOTIFYICON_VERSION;
            Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        let _ = TRAY_WINDOW.set(hwnd as isize);
        INSTALLED.store(true, Ordering::Release);
        let _ = ready.send(Ok(()));

        let mut message = windows_sys::Win32::UI::WindowsAndMessaging::MSG::default();
        while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data);
            DestroyIcon(icon);
            DestroyWindow(hwnd);
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> isize {
        match message {
            SINGLE_INSTANCE_MESSAGE => {
                if let Some(main_hwnd) = main_hwnd(hwnd) {
                    restore(main_hwnd);
                }
                0
            }
            TRAY_MESSAGE => {
                if wparam as u32 != TRAY_ICON_ID {
                    return 0;
                }
                match lparam as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        if let Some(main_hwnd) = main_hwnd(hwnd) {
                            restore(main_hwnd);
                        }
                    }
                    WM_RBUTTONUP => show_menu(hwnd),
                    _ => {}
                }
                0
            }
            WM_CLOSE => {
                unsafe {
                    DestroyWindow(hwnd);
                    PostQuitMessage(0);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    fn main_hwnd(hwnd: HWND) -> Option<HWND> {
        let _ = hwnd;
        MAIN_WINDOW.get().copied().map(|hwnd| hwnd as HWND)
    }

    fn show_menu(hwnd: HWND) {
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return;
        }
        append(menu, TRAY_COMMAND_TOGGLE, "启用/暂停划词");
        append(menu, TRAY_COMMAND_SETTINGS, "设置");
        append(menu, TRAY_COMMAND_QUIT, "退出");
        let mut point = POINT::default();
        unsafe {
            GetCursorPos(&mut point);
        }
        unsafe {
            let command = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                point.x,
                point.y,
                0,
                hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            match command as usize {
                TRAY_COMMAND_TOGGLE => {
                    let enabled = !SELECTION_ENABLED.load(Ordering::Acquire);
                    SELECTION_ENABLED.store(enabled, Ordering::Release);
                    selection::set_enabled(enabled);
                }
                TRAY_COMMAND_SETTINGS => {
                    if let Some(main_hwnd) = main_hwnd(hwnd) {
                        restore(main_hwnd);
                    }
                }
                TRAY_COMMAND_QUIT => {
                    if let Some(main_hwnd) = main_hwnd(hwnd) {
                        request_quit(main_hwnd);
                    }
                }
                _ => {}
            }
        }
    }

    fn append(menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU, id: usize, text: &str) {
        let label: Vec<u16> = text.encode_utf16().chain([0]).collect();
        unsafe {
            AppendMenuW(menu, MF_STRING, id, label.as_ptr());
        }
    }

    fn icon_handle() -> Option<windows_sys::Win32::UI::WindowsAndMessaging::HICON> {
        let count = u16::from_le_bytes(ICON_FILE.get(4..6)?.try_into().ok()?) as usize;
        let entries = ICON_FILE.get(6..6 + count * 16)?;
        let entry = entries.chunks_exact(16).last()?;
        let len = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        let frame = ICON_FILE.get(offset..offset.checked_add(len)?)?;
        let mut aligned = vec![0u32; frame.len().div_ceil(4)];
        unsafe {
            std::ptr::copy_nonoverlapping(frame.as_ptr(), aligned.as_mut_ptr().cast(), frame.len());
        }
        let icon = unsafe {
            CreateIconFromResourceEx(
                aligned.as_mut_ptr().cast(),
                frame.len() as u32,
                1,
                0x0003_0000,
                32,
                32,
                0,
            )
        };
        (!icon.is_null()).then_some(icon)
    }
}

#[cfg(target_os = "windows")]
pub(crate) use windows_tray::{hide, install, is_installed, is_quitting, request_restore};

#[cfg(not(target_os = "windows"))]
pub(crate) fn is_quitting() -> bool {
    false
}
#[cfg(not(target_os = "windows"))]
pub(crate) fn is_installed() -> bool {
    false
}
#[cfg(not(target_os = "windows"))]
pub(crate) fn request_restore() {}
#[cfg(not(target_os = "windows"))]
pub(crate) fn hide(_: &gpui::Window) {}
