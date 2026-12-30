//! Windows global selection capture, migrated from MiniTrans's selection.rs.

use tokio::sync::mpsc::UnboundedSender;

pub(crate) enum SelectionEvent {
    Dismiss,
    Escape,
    Selected { text: String, x: i32, y: i32 },
}

#[cfg(not(windows))]
pub(crate) fn install(_: UnboundedSender<SelectionEvent>) -> Result<(), String> {
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn set_enabled(_: bool) {}

#[cfg(not(windows))]
pub(crate) fn shutdown() {}

#[cfg(windows)]
mod win {
    use super::{SelectionEvent, UnboundedSender};
    use std::{
        cell::OnceCell,
        io::Write,
        sync::{
            Mutex, OnceLock,
            atomic::{AtomicU32, AtomicUsize, Ordering},
            mpsc,
        },
        thread,
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            UI::Accessibility::{
                CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationTextPattern,
                UIA_TextPatternId,
            },
        },
        core::Interface,
    };
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, GetLastError, GlobalFree, HWND, LPARAM, LRESULT, POINT, SetLastError,
            WPARAM,
        },
        Globalization::{CP_ACP, MultiByteToWideChar},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
                GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard,
                RegisterClipboardFormatW, SetClipboardData,
            },
            LibraryLoader::GetModuleHandleW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, GetDoubleClickTime, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
                KEYEVENTF_KEYUP, SendInput, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN,
                VK_SHIFT,
            },
            WindowsAndMessaging::{
                CURSOR_SHOWING, CURSORINFO, CallNextHookEx, CopyImage, CreateWindowExW,
                DestroyWindow, DispatchMessageW, GA_ROOT, GetAncestor, GetCursorInfo,
                GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowThreadProcessId,
                HTBORDER, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLOSE, HTHSCROLL,
                HTLEFT, HTMAXBUTTON, HTMENU, HTMINBUTTON, HTRIGHT, HTSIZE, HTSYSMENU, HTTOP,
                HTTOPLEFT, HTTOPRIGHT, HTVSCROLL, HWND_MESSAGE, IDC_CROSS, IDC_SIZE, IDC_SIZEALL,
                IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IMAGE_BITMAP, KBDLLHOOKSTRUCT,
                LLKHF_INJECTED, LLMHF_INJECTED, LR_CREATEDIBSECTION, LoadCursorW, MSG,
                MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SM_CXDOUBLECLK,
                SM_CYDOUBLECLK, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT,
                SendMessageTimeoutW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
                WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
                WM_MBUTTONDOWN, WM_NCHITTEST, WM_QUIT, WM_RBUTTONDOWN, WM_XBUTTONDOWN,
                WindowFromPoint,
            },
        },
    };

    const CF_TEXT: u32 = 1;
    const CF_UNICODETEXT: u32 = 13;

    #[derive(Clone, Copy)]
    struct MouseEvent {
        x: i32,
        y: i32,
        down: bool,
        left_button: bool,
        at: Instant,
        gesture: usize,
        preferences: usize,
        operation_cursor: bool,
        hit_window: isize,
        target_window: isize,
    }

    enum HookEvent {
        Mouse(MouseEvent),
        Escape,
    }

    thread_local! {
        // Low-level hooks run on the thread that installs them. Its exit also closes the
        // channel and releases the worker if the message pump stops or startup times out.
        static HOOK_EVENTS: OnceCell<mpsc::SyncSender<HookEvent>> = const { OnceCell::new() };
    }
    static HOOK_THREAD: Mutex<Option<thread::JoinHandle<()>>> = Mutex::new(None);
    static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);
    static DROPPED_EVENTS: AtomicUsize = AtomicUsize::new(0);
    static GESTURE: AtomicUsize = AtomicUsize::new(0);
    // The low bit is the preference. The remaining bits invalidate queued gestures on toggles.
    static PREFERENCES: AtomicUsize = AtomicUsize::new(0);
    static OPERATION_CURSORS: OnceLock<[usize; 7]> = OnceLock::new();

    // UIA remains available for these applications. Synthetic Ctrl+C is blocked.
    const COPY_FALLBACK_BLOCKLIST: &[&str] = &[
        "WindowsTerminal.exe",
        "WindowsTerminalPreview.exe",
        "OpenConsole.exe",
        "conhost.exe",
        "cmd.exe",
        "powershell.exe",
        "pwsh.exe",
        "SnippingTool.exe",
        "ScreenClippingHost.exe",
    ];

    pub(crate) fn set_enabled(enabled: bool) {
        let _ = PREFERENCES.try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
            (current & 1 != usize::from(enabled))
                .then(|| current.wrapping_add(2) & !1 | usize::from(enabled))
        });
    }

    pub(crate) fn install(events: UnboundedSender<SelectionEvent>) -> Result<(), String> {
        let mut active_thread = HOOK_THREAD
            .lock()
            .map_err(|_| "划词监听启动状态不可用".to_string())?;
        if active_thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
        {
            return Ok(());
        }
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("minitrans-hook".into())
            .spawn(move || hook_thread(events, ready_tx))
            .map_err(|e| format!("cannot start selection hook thread: {e}"))?;
        ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| format!("selection hook startup timed out: {e}"))??;
        *active_thread = Some(thread);
        Ok(())
    }

    pub(crate) fn shutdown() {
        set_enabled(false);
        let thread_id = HOOK_THREAD_ID.load(Ordering::Acquire);
        if thread_id != 0 {
            unsafe { PostThreadMessageW(thread_id, WM_QUIT, 0, 0) };
        }
        if let Ok(mut thread) = HOOK_THREAD.lock()
            && let Some(thread) = thread.take()
        {
            let _ = thread.join();
        }
    }

    fn hook_thread(
        events: UnboundedSender<SelectionEvent>,
        ready: mpsc::SyncSender<Result<(), String>>,
    ) {
        HOOK_THREAD_ID.store(
            unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() },
            Ordering::Release,
        );
        let mut queue_message = MSG::default();
        unsafe { PeekMessageW(&mut queue_message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE) };
        let (tx, rx) = mpsc::sync_channel(256);
        let _ = OPERATION_CURSORS.set(
            [
                IDC_CROSS,
                IDC_SIZE,
                IDC_SIZEALL,
                IDC_SIZENESW,
                IDC_SIZENS,
                IDC_SIZENWSE,
                IDC_SIZEWE,
            ]
            .map(|cursor| unsafe { LoadCursorW(std::ptr::null_mut(), cursor) } as usize),
        );

        // A private message-only HWND makes EmptyClipboard/SetClipboardData independent of the
        // main window and does not add a visible or focusable window.
        let static_class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        let owner = unsafe {
            CreateWindowExW(
                0,
                static_class.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                module,
                std::ptr::null(),
            )
        };
        if owner.is_null() {
            log("selection clipboard owner unavailable; UI Automation remains available");
        }

        let mouse = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), module, 0) };
        if mouse.is_null() {
            let _ = ready.send(Err(format!(
                "SetWindowsHookExW(WH_MOUSE_LL) failed: {}",
                std::io::Error::last_os_error()
            )));
            if !owner.is_null() {
                unsafe { DestroyWindow(owner) };
            }
            return;
        }
        let keyboard = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0) };
        if keyboard.is_null() {
            let _ = ready.send(Err(format!(
                "SetWindowsHookExW(WH_KEYBOARD_LL) failed: {}",
                std::io::Error::last_os_error()
            )));
            unsafe { UnhookWindowsHookEx(mouse) };
            if !owner.is_null() {
                unsafe { DestroyWindow(owner) };
            }
            return;
        }

        let owner_handle = owner as isize;
        let worker = thread::Builder::new()
            .name("minitrans-selection-worker".into())
            .spawn(move || selection_worker(events, rx, owner_handle));
        let ready_result = match worker {
            Ok(_) => {
                HOOK_EVENTS.with(|events| {
                    let _ = events.set(tx);
                });
                Ok(())
            }
            Err(error) => Err(format!("cannot start selection worker: {error}")),
        };
        let installed = ready_result.is_ok();
        let ready_received = ready.send(ready_result).is_ok();

        // LL hooks are delivered to this thread. The message pump also serves the clipboard HWND.
        if installed && ready_received {
            let mut msg = MSG::default();
            let mut status = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
            while status > 0 {
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    status = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
                }
            }
            if status < 0 {
                log(&format!(
                    "selection message pump failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
        unsafe {
            UnhookWindowsHookEx(keyboard);
            UnhookWindowsHookEx(mouse);
            if !owner.is_null() {
                DestroyWindow(owner);
            }
        }
        HOOK_THREAD_ID.store(0, Ordering::Release);
    }

    fn enqueue(event: HookEvent) {
        let _ = HOOK_EVENTS.try_with(|events| {
            if let Some(sender) = events.get()
                && let Err(mpsc::TrySendError::Full(_)) = sender.try_send(event)
            {
                DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
            }
        });
    }

    unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let message = wparam as u32;
        if code >= 0
            && matches!(
                message,
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
            )
        {
            let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
            if info.flags & LLMHF_INJECTED == 0 {
                let down = message != WM_LBUTTONUP;
                let gesture = if down {
                    GESTURE.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
                } else {
                    GESTURE.load(Ordering::Acquire)
                };
                let preferences = PREFERENCES.load(Ordering::Acquire);
                enqueue(HookEvent::Mouse(MouseEvent {
                    x: info.pt.x,
                    y: info.pt.y,
                    down,
                    left_button: matches!(message, WM_LBUTTONDOWN | WM_LBUTTONUP),
                    at: Instant::now(),
                    gesture,
                    preferences,
                    // Observe the cursor before the click changes it. Window queries run in the worker.
                    operation_cursor: message == WM_LBUTTONDOWN
                        && preferences & 1 != 0
                        && is_obvious_operation_cursor(),
                    hit_window: 0,
                    target_window: 0,
                }));
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && wparam as u32 == WM_KEYDOWN {
            let key = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            if key.flags & LLKHF_INJECTED == 0 && key.vkCode == u32::from(VK_ESCAPE) {
                GESTURE.fetch_add(1, Ordering::AcqRel);
                enqueue(HookEvent::Escape);
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    fn selection_worker(
        events: UnboundedSender<SelectionEvent>,
        rx: mpsc::Receiver<HookEvent>,
        owner: isize,
    ) {
        let com = ComApartment::initialize();
        let automation = com.as_ref().and_then(|_| create_automation());
        let mut pressed: Option<MouseEvent> = None;
        let mut last_click: Option<MouseEvent> = None;
        let mut pending_restore = None;
        while let Ok(event) = rx.recv() {
            if events.is_closed() {
                return;
            }
            if DROPPED_EVENTS.swap(0, Ordering::Relaxed) > 0 {
                pressed = None;
                last_click = None;
                let _ = events.send(SelectionEvent::Dismiss);
            }
            let HookEvent::Mouse(mut release) = event else {
                pressed = None;
                last_click = None;
                let _ = events.send(SelectionEvent::Escape);
                continue;
            };
            if release.preferences != PREFERENCES.load(Ordering::Acquire) {
                pressed = None;
                last_click = None;
                continue;
            }
            let point = POINT {
                x: release.x,
                y: release.y,
            };
            release.hit_window = unsafe { WindowFromPoint(point) } as isize;
            release.target_window = root_window(release.hit_window as HWND);
            let pid = window_process_id(release.target_window as HWND);
            let own_click = pid == Some(std::process::id());
            if release.down {
                let capture_enabled = release.preferences & 1 != 0;
                pressed = (capture_enabled && !own_click && release.left_button).then_some(release);
                if pressed.is_none() {
                    last_click = None;
                }
                if !own_click && capture_enabled {
                    let _ = events.send(SelectionEvent::Dismiss);
                }
                continue;
            }
            let Some(start) = pressed.take() else {
                continue;
            };
            if own_click
                || start.gesture != release.gesture
                || start.preferences != release.preferences
                || start.operation_cursor
                || start.target_window != release.target_window
                || release.target_window == 0
            {
                last_click = None;
                continue;
            }

            let double_clicked = if drag_reaches_threshold(start, release) {
                last_click = None;
                false
            } else if last_click
                .take()
                .is_some_and(|previous| is_system_double_click(previous, start))
            {
                true
            } else {
                last_click = Some(release);
                continue;
            };
            if !gesture_is_current(release)
                || hit_is_explicitly_non_client(start)
                || hit_is_explicitly_non_client(release)
            {
                continue;
            }
            // The low-level hook runs before the application receives button-up.
            thread::sleep(Duration::from_millis(if double_clicked { 45 } else { 20 }));
            if !gesture_is_current(release) {
                continue;
            }
            let Some(pid) = pid else {
                continue;
            };
            let text = automation
                .as_ref()
                .and_then(|uia| read_uia_selection(uia, pid))
                .or_else(|| copy_selection(owner as HWND, release, pid, &mut pending_restore));
            if let Some(text) = text.as_deref().map(str::trim)
                && !text.is_empty()
                && gesture_is_current(release)
            {
                let _ = events.send(SelectionEvent::Selected {
                    text: text.to_owned(),
                    x: release.x,
                    y: release.y,
                });
            }
        }
    }

    fn log(message: &str) {
        let _ = writeln!(std::io::stderr().lock(), "{message}");
    }

    fn root_window(window: HWND) -> isize {
        if window.is_null() {
            return 0;
        }
        let root = unsafe { GetAncestor(window, GA_ROOT) };
        if root.is_null() {
            window as isize
        } else {
            root as isize
        }
    }

    fn drag_reaches_threshold(start: MouseEvent, end: MouseEvent) -> bool {
        // Clamp before squaring so even extreme signed screen coordinates are safe.
        let dx = start.x.abs_diff(end.x).min(6);
        let dy = start.y.abs_diff(end.y).min(6);
        dx * dx + dy * dy >= 36
    }

    fn is_system_double_click(previous_release: MouseEvent, current_press: MouseEvent) -> bool {
        let elapsed = current_press
            .at
            .saturating_duration_since(previous_release.at);
        let timeout = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
        let width = unsafe { GetSystemMetrics(SM_CXDOUBLECLK) }
            .unsigned_abs()
            .max(1);
        let height = unsafe { GetSystemMetrics(SM_CYDOUBLECLK) }
            .unsigned_abs()
            .max(1);
        previous_release.target_window == current_press.target_window
            && previous_release.preferences == current_press.preferences
            && elapsed <= timeout
            && previous_release.x.abs_diff(current_press.x) <= width
            && previous_release.y.abs_diff(current_press.y) <= height
    }

    fn is_obvious_operation_cursor() -> bool {
        let Some(cursors) = OPERATION_CURSORS.get() else {
            return false;
        };
        let mut cursor = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { GetCursorInfo(&mut cursor) == 0 } || cursor.flags & CURSOR_SHOWING == 0 {
            return false;
        }
        cursors
            .iter()
            .any(|&handle| handle != 0 && cursor.hCursor as usize == handle)
    }

    fn hit_is_explicitly_non_client(event: MouseEvent) -> bool {
        let point = (((event.x as u32) & 0xffff) | (((event.y as u32) & 0xffff) << 16)) as LPARAM;
        let explicit_non_client = |hwnd: isize| -> Option<bool> {
            let mut hit = 0;
            let answered = unsafe {
                SendMessageTimeoutW(
                    hwnd as HWND,
                    WM_NCHITTEST,
                    0,
                    point,
                    SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                    30,
                    &mut hit,
                )
            };
            if answered == 0 {
                return None;
            }
            let hit = hit as u32;
            Some(matches!(
                hit,
                HTCAPTION
                    | HTBORDER
                    | HTSIZE
                    | HTMINBUTTON
                    | HTMAXBUTTON
                    | HTCLOSE
                    | HTSYSMENU
                    | HTMENU
                    | HTHSCROLL
                    | HTVSCROLL
                    | HTLEFT
                    | HTRIGHT
                    | HTTOP
                    | HTTOPLEFT
                    | HTTOPRIGHT
                    | HTBOTTOM
                    | HTBOTTOMLEFT
                    | HTBOTTOMRIGHT
            ))
        };
        if event.hit_window == 0 || root_window(event.hit_window as HWND) != event.target_window {
            return false;
        }
        // A timeout or unsupported hit-test must not swallow normal selection. Only explicit
        // title-bar, window-control, scroll-bar or resize hit codes block the gesture.
        explicit_non_client(event.target_window) == Some(true)
            || (event.hit_window != event.target_window
                && explicit_non_client(event.hit_window) == Some(true))
    }

    fn gesture_is_current(event: MouseEvent) -> bool {
        event.preferences & 1 != 0
            && PREFERENCES.load(Ordering::Acquire) == event.preferences
            && GESTURE.load(Ordering::Acquire) == event.gesture
            && root_window(unsafe { GetForegroundWindow() }) == event.target_window
    }

    fn window_process_id(hwnd: HWND) -> Option<u32> {
        let mut pid = 0;
        let thread_id = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        (thread_id != 0 && pid != 0).then_some(pid)
    }

    fn copy_fallback_allowed(pid: u32) -> bool {
        if COPY_FALLBACK_BLOCKLIST.is_empty() {
            return true;
        }
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            log("selection copy fallback blocked: target process name unavailable");
            return false;
        }
        // QueryFullProcessImageNameW supports paths longer than MAX_PATH.
        let mut path = vec![0u16; 32_768];
        let mut len = path.len() as u32;
        let ok = unsafe {
            let ok = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                path.as_mut_ptr(),
                &mut len,
            );
            CloseHandle(process);
            ok
        };
        if ok == 0 || len == 0 {
            log("selection copy fallback blocked: process name query failed");
            return false;
        }
        let path = String::from_utf16_lossy(&path[..len as usize]);
        let name = path.rsplit(['\\', '/']).next().unwrap_or_default();
        let allowed = !COPY_FALLBACK_BLOCKLIST
            .iter()
            .any(|blocked| name.eq_ignore_ascii_case(blocked));
        if !allowed {
            log(&format!("selection copy fallback blocked for {name}"));
        }
        allowed
    }

    struct ComApartment;

    impl ComApartment {
        fn initialize() -> Option<Self> {
            let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if result.is_ok() {
                Some(Self)
            } else {
                log(&format!(
                    "selection UIA COM initialization failed: {result:?}"
                ));
                None
            }
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    fn create_automation() -> Option<IUIAutomation> {
        let result: windows::core::Result<IUIAutomation> =
            unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) };
        match result {
            Ok(uia) => {
                if let Ok(settings) = uia.cast::<IUIAutomation2>() {
                    unsafe {
                        let _ = settings.SetConnectionTimeout(200);
                        let _ = settings.SetTransactionTimeout(200);
                    }
                }
                Some(uia)
            }
            Err(error) => {
                log(&format!("selection UIA initialization failed: {error}"));
                None
            }
        }
    }

    fn read_uia_selection(uia: &IUIAutomation, pid: u32) -> Option<String> {
        unsafe {
            let element = uia.GetFocusedElement().ok()?;
            if element.CurrentProcessId().ok()? as u32 != pid {
                return None;
            }
            let pattern: IUIAutomationTextPattern =
                element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
            let ranges = pattern.GetSelection().ok()?;
            let mut selected = Vec::new();
            for index in 0..ranges.Length().ok()? {
                if let Ok(text) = ranges.GetElement(index).and_then(|range| range.GetText(-1)) {
                    let text = text.to_string();
                    if !text.trim().is_empty() {
                        selected.push(text);
                    }
                }
            }
            (!selected.is_empty()).then(|| selected.join("\n"))
        }
    }

    struct ClipboardFormatBackup {
        format: u32,
        handle: isize,
    }

    impl Drop for ClipboardFormatBackup {
        fn drop(&mut self) {
            if self.handle != 0 {
                unsafe {
                    if matches!(self.format, 2 | 130) {
                        windows_sys::Win32::Graphics::Gdi::DeleteObject(self.handle as _);
                    } else {
                        GlobalFree(self.handle as _);
                    }
                }
            }
        }
    }

    struct ClipboardBackup {
        formats: Vec<ClipboardFormatBackup>,
        complete: bool,
    }

    impl ClipboardBackup {
        fn capture(owner: HWND) -> Result<(Self, u32), String> {
            let mut opened = false;
            for attempt in 0..4 {
                if unsafe { OpenClipboard(owner) } != 0 {
                    opened = true;
                    break;
                }
                if attempt < 3 {
                    thread::sleep(Duration::from_millis(12));
                }
            }
            if !opened {
                return Err(format!(
                    "cannot open clipboard for backup after retries: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let captured = (|| {
                let mut backup = ClipboardBackup {
                    formats: Vec::new(),
                    complete: true,
                };
                let mut available_formats = Vec::new();
                let mut format = 0;
                loop {
                    unsafe { SetLastError(0) };
                    let next = unsafe { EnumClipboardFormats(format) };
                    if next == 0 {
                        if unsafe { GetLastError() } != 0 {
                            backup.complete = false;
                            log(
                                "selection clipboard backup: format enumeration ended with an error; continuing with captured formats",
                            );
                        }
                        break;
                    }
                    available_formats.push(next);
                    format = next;
                }

                let mut total_bytes = 0usize;
                for next in available_formats {
                    let handle = unsafe { GetClipboardData(next) };
                    if handle.is_null() {
                        backup.complete = false;
                        log(&format!(
                            "selection clipboard backup skipped unreadable format {next}"
                        ));
                        continue;
                    }
                    if next == 2 || next == 130 {
                        let bitmap =
                            unsafe { CopyImage(handle, IMAGE_BITMAP, 0, 0, LR_CREATEDIBSECTION) };
                        if bitmap.is_null() {
                            backup.complete = false;
                            log(&format!(
                                "selection clipboard backup skipped unreadable bitmap format {next}"
                            ));
                            continue;
                        }
                        backup.formats.push(ClipboardFormatBackup {
                            format: next,
                            handle: bitmap as isize,
                        });
                    } else {
                        let size = unsafe { GlobalSize(handle) };
                        if size == 0
                            || size > 64 * 1024 * 1024
                            || total_bytes.saturating_add(size) > 256 * 1024 * 1024
                        {
                            backup.complete = false;
                            log(&format!(
                                "selection clipboard backup skipped oversized format {next} ({size} bytes)"
                            ));
                            continue;
                        }
                        let data = unsafe { GlobalLock(handle) };
                        if data.is_null() {
                            backup.complete = false;
                            log(&format!(
                                "selection clipboard backup skipped locked format {next}"
                            ));
                            continue;
                        }
                        let copy = unsafe { GlobalAlloc(GMEM_MOVEABLE, size) };
                        let destination = if copy.is_null() {
                            std::ptr::null_mut()
                        } else {
                            unsafe { GlobalLock(copy) }
                        };
                        if destination.is_null() {
                            unsafe {
                                GlobalUnlock(handle);
                                if !copy.is_null() {
                                    GlobalFree(copy);
                                }
                            }
                            backup.complete = false;
                            continue;
                        }
                        unsafe {
                            std::ptr::copy_nonoverlapping(
                                data.cast::<u8>(),
                                destination.cast::<u8>(),
                                size,
                            );
                            GlobalUnlock(copy);
                            GlobalUnlock(handle);
                        }
                        total_bytes += size;
                        backup.formats.push(ClipboardFormatBackup {
                            format: next,
                            handle: copy as isize,
                        });
                    }
                }
                Ok((backup, unsafe { GetClipboardSequenceNumber() }))
            })();
            unsafe { CloseClipboard() };
            captured
        }

        fn restore(
            &mut self,
            owner: HWND,
            target_pid: u32,
            expected_sequence: u32,
        ) -> Result<(), String> {
            if !self.complete {
                return Err(
                    "clipboard backup was incomplete; refusing to replace original clipboard data"
                        .to_string(),
                );
            }
            if unsafe { OpenClipboard(owner) } == 0 {
                return Err(format!(
                    "cannot open clipboard for restore: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let restored = (|| {
                // Check again while holding the clipboard open, so an intervening copy survives.
                if unsafe { GetClipboardSequenceNumber() } != expected_sequence
                    || !clipboard_owned_by_target(unsafe { GetClipboardOwner() }, target_pid)
                {
                    return Ok(());
                }
                if unsafe { EmptyClipboard() } == 0 {
                    return Err("cannot clear temporary selection from clipboard".to_string());
                }
                let mut failed_format = None;
                for item in &mut self.formats {
                    if unsafe { SetClipboardData(item.format, item.handle as _) }.is_null() {
                        failed_format.get_or_insert(item.format);
                    } else {
                        // After a successful transfer Windows owns the handle.
                        item.handle = 0;
                    }
                }
                if !self.formats.is_empty() && !set_history_exclusion_marker() {
                    log("selection restore history exclusion marker unavailable");
                }
                match failed_format {
                    Some(format) => Err(format!("cannot restore clipboard format {format}")),
                    None => Ok(()),
                }
            })();
            unsafe { CloseClipboard() };
            restored
        }
    }

    fn history_marker_format() -> u32 {
        registered_clipboard_format("CanIncludeInClipboardHistory")
    }

    fn registered_clipboard_format(name: &str) -> u32 {
        let name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    }

    fn set_history_exclusion_marker() -> bool {
        let format = history_marker_format();
        if format == 0 {
            return false;
        }
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of::<u32>()) };
        if memory.is_null() {
            return false;
        }
        let destination = unsafe { GlobalLock(memory) };
        if destination.is_null() {
            unsafe { GlobalFree(memory) };
            return false;
        }
        unsafe {
            *destination.cast::<u32>() = 0;
            GlobalUnlock(memory);
        }
        if unsafe { SetClipboardData(format, memory) }.is_null() {
            unsafe { GlobalFree(memory) };
            false
        } else {
            true
        }
    }

    struct ClipboardRestoreGuard {
        backup: Option<ClipboardBackup>,
        owner: isize,
        target_pid: u32,
        original_sequence: u32,
        changed_sequence: Option<u32>,
    }

    impl ClipboardRestoreGuard {
        fn observe_target_copy(&mut self) -> Option<u32> {
            if self.changed_sequence.is_some() {
                return self.changed_sequence;
            }
            let sequence = unsafe { GetClipboardSequenceNumber() };
            let clipboard_owner = unsafe { GetClipboardOwner() };
            if sequence != 0
                && sequence != self.original_sequence
                && clipboard_owned_by_target(clipboard_owner, self.target_pid)
                && unsafe { GetClipboardSequenceNumber() } == sequence
            {
                self.changed_sequence = Some(sequence);
            }
            self.changed_sequence
        }

        fn start_restore(&mut self) -> Option<thread::JoinHandle<()>> {
            let expected_sequence = self.changed_sequence?;
            let mut backup = self.backup.take()?;
            let owner = self.owner;
            let target_pid = self.target_pid;
            match thread::Builder::new()
                .name("minitrans-clipboard-restore".into())
                .spawn(move || {
                    for attempt in 0..3 {
                        if unsafe { GetClipboardSequenceNumber() } != expected_sequence {
                            return;
                        }
                        match backup.restore(owner as HWND, target_pid, expected_sequence) {
                            Ok(()) => return,
                            Err(error) => log(&format!(
                                "selection clipboard restore attempt {} failed: {error}",
                                attempt + 1
                            )),
                        }
                        if attempt < 2 {
                            thread::sleep(Duration::from_millis(20));
                        }
                    }
                }) {
                Ok(worker) => Some(worker),
                Err(error) => {
                    log(&format!(
                        "selection clipboard restore worker could not start: {error}"
                    ));
                    None
                }
            }
        }
    }

    impl Drop for ClipboardRestoreGuard {
        fn drop(&mut self) {
            self.start_restore();
        }
    }

    fn read_unicode_clipboard_text(expected_sequence: u32, pid: u32) -> Option<String> {
        let mut opened = false;
        for attempt in 0..4 {
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                opened = true;
                break;
            }
            if attempt < 3 {
                thread::sleep(Duration::from_millis(10));
            }
        }
        if !opened {
            log(&format!(
                "selection clipboard text read failed: OpenClipboard remained busy: {}",
                std::io::Error::last_os_error()
            ));
            return None;
        }

        if unsafe { GetClipboardSequenceNumber() } != expected_sequence
            || !clipboard_owned_by_target(unsafe { GetClipboardOwner() }, pid)
        {
            unsafe { CloseClipboard() };
            return None;
        }

        let result = unsafe {
            let unicode_data = GetClipboardData(CF_UNICODETEXT);
            if !unicode_data.is_null() {
                let size = GlobalSize(unicode_data);
                if size < std::mem::size_of::<u16>() || size > 4 * 1024 * 1024 {
                    None
                } else {
                    let pointer = GlobalLock(unicode_data).cast::<u16>();
                    if pointer.is_null() {
                        None
                    } else {
                        let units =
                            std::slice::from_raw_parts(pointer, size / std::mem::size_of::<u16>());
                        let length = units
                            .iter()
                            .position(|unit| *unit == 0)
                            .unwrap_or(units.len());
                        let text = String::from_utf16_lossy(&units[..length]);
                        GlobalUnlock(unicode_data);
                        Some(text)
                    }
                }
            } else {
                let ansi_data = GetClipboardData(CF_TEXT);
                if ansi_data.is_null() {
                    None
                } else {
                    let size = GlobalSize(ansi_data);
                    if size == 0 || size > 4 * 1024 * 1024 {
                        None
                    } else {
                        let pointer = GlobalLock(ansi_data).cast::<u8>();
                        if pointer.is_null() {
                            None
                        } else {
                            let bytes = std::slice::from_raw_parts(pointer, size);
                            let length = bytes.iter().position(|byte| *byte == 0).unwrap_or(size);
                            let bytes = &bytes[..length];
                            let wide_len = MultiByteToWideChar(
                                CP_ACP,
                                0,
                                bytes.as_ptr(),
                                bytes.len().min(i32::MAX as usize) as i32,
                                std::ptr::null_mut(),
                                0,
                            );
                            let text = if wide_len <= 0 {
                                None
                            } else {
                                let mut wide = vec![0u16; wide_len as usize];
                                let converted = MultiByteToWideChar(
                                    CP_ACP,
                                    0,
                                    bytes.as_ptr(),
                                    bytes.len().min(i32::MAX as usize) as i32,
                                    wide.as_mut_ptr(),
                                    wide_len,
                                );
                                (converted == wide_len).then(|| String::from_utf16_lossy(&wide))
                            };
                            GlobalUnlock(ansi_data);
                            text
                        }
                    }
                }
            }
        };
        unsafe { CloseClipboard() };
        result
    }

    fn clipboard_owned_by_target(owner: HWND, pid: u32) -> bool {
        window_process_id(owner) == Some(pid)
    }

    fn copy_selection(
        owner: HWND,
        event: MouseEvent,
        pid: u32,
        pending: &mut Option<thread::JoinHandle<()>>,
    ) -> Option<String> {
        // A fallback while a previous restore is pending would snapshot the temporary payload.
        if owner.is_null() || pending.as_ref().is_some_and(|worker| !worker.is_finished()) {
            return None;
        }
        *pending = None;
        if !gesture_is_current(event) {
            log("selection copy fallback skipped: foreground window changed");
            return None;
        }
        if !copy_fallback_allowed(pid) {
            return None;
        }
        let foreground = unsafe { GetForegroundWindow() };
        if root_window(foreground) != event.target_window
            || window_process_id(foreground) != Some(pid)
        {
            log("selection copy fallback skipped: foreground process changed");
            return None;
        }
        let (backup, seq_before) = match ClipboardBackup::capture(owner) {
            Ok((backup, sequence)) if backup.complete && sequence != 0 => (backup, sequence),
            Ok(_) => {
                log("selection copy fallback skipped: clipboard snapshot was incomplete");
                return None;
            }
            Err(error) => {
                log(&format!("selection copy fallback skipped: {error}"));
                return None;
            }
        };
        if unsafe { GetClipboardSequenceNumber() } != seq_before
            || !gesture_is_current(event)
            || [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, b'C' as u16]
                .into_iter()
                .any(|key| unsafe { GetAsyncKeyState(key as i32) } < 0)
        {
            return None;
        }
        let mut restore = ClipboardRestoreGuard {
            backup: Some(backup),
            owner: owner as isize,
            target_pid: pid,
            original_sequence: seq_before,
            changed_sequence: None,
        };
        let inputs = [
            key_input(VK_CONTROL, false),
            key_input(b'C' as u16, false),
            key_input(b'C' as u16, true),
            key_input(VK_CONTROL, true),
        ];
        let sent = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        if sent != inputs.len() as u32 {
            log(&format!(
                "selection copy SendInput incomplete: sent {sent}/{} events",
                inputs.len()
            ));
            if sent > 0 {
                let release_keys = if sent != 2 {
                    &inputs[3..]
                } else {
                    &inputs[2..]
                };
                unsafe {
                    SendInput(
                        release_keys.len() as u32,
                        release_keys.as_ptr(),
                        std::mem::size_of::<INPUT>() as i32,
                    );
                }
                let release_deadline = Instant::now() + Duration::from_millis(150);
                while Instant::now() < release_deadline {
                    if restore.observe_target_copy().is_some() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(15));
                }
            }
            *pending = restore.start_restore();
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(250);
        let mut saw_sequence_change = false;
        let mut saw_empty_text = false;
        loop {
            let sequence = unsafe { GetClipboardSequenceNumber() };
            let captured_sequence = restore.observe_target_copy();
            if sequence != 0 && sequence != seq_before {
                saw_sequence_change = true;
                // An unrelated copy can also change the sequence number.
                if captured_sequence != Some(sequence) {
                    *pending = restore.start_restore();
                    return None;
                } else {
                    match read_unicode_clipboard_text(sequence, pid) {
                        Some(text) if !text.trim().is_empty() => {
                            if unsafe { GetClipboardSequenceNumber() } == sequence {
                                *pending = restore.start_restore();
                                return Some(text);
                            }
                        }
                        Some(_) => saw_empty_text = true,
                        None => saw_empty_text = true,
                    }
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                *pending = restore.start_restore();
                if !saw_sequence_change {
                    log(
                        "selection copy fallback failed: clipboard sequence number did not change after Ctrl+C",
                    );
                } else if saw_empty_text {
                    log(
                        "selection copy fallback failed: clipboard sequence changed but CF_UNICODETEXT was empty or unavailable",
                    );
                } else {
                    log(
                        "selection copy fallback failed: clipboard changed without readable text from the target process",
                    );
                }
                return None;
            }
            thread::sleep(remaining.min(Duration::from_millis(15)));
        }
    }

    fn key_input(vk: u16, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }
}

#[cfg(windows)]
pub(crate) use win::{install, set_enabled, shutdown};
