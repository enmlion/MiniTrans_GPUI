use gpui::{App, Pixels, Window};

pub(super) const WIDTH: f32 = 375.0;
pub(super) const MIN_HEIGHT: f32 = 110.0;
pub(super) const MAX_HEIGHT: f32 = 400.0;

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{cell::Cell, io, ptr};
    use windows_sys::Win32::{
        Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SetLastError, WPARAM},
        Graphics::Dwm::{
            DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_NONE, DwmSetWindowAttribute,
        },
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClientRect, GetCursorPos,
                GetForegroundWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect,
                HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP,
                HTTOPLEFT, HTTOPRIGHT, IsIconic, IsWindow, IsWindowVisible, IsZoomed, LWA_ALPHA,
                MINMAXINFO, PostMessageW, SC_MAXIMIZE, SC_SIZE, SIZE_RESTORED, SW_RESTORE,
                SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
                SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos,
                ShowWindow, WINDOWPLACEMENT, WINDOWPOS, WM_ACTIVATE, WM_APP, WM_DPICHANGED,
                WM_GETMINMAXINFO, WM_MOUSEMOVE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK,
                WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_SHOWWINDOW, WM_SIZE, WM_SYSCOMMAND,
                WM_WINDOWPOSCHANGED, WM_WINDOWPOSCHANGING, WS_EX_LAYERED, WS_MAXIMIZEBOX,
                WS_THICKFRAME, WindowFromPoint,
            },
        },
    };

    const SUBCLASS_ID: usize = 1;
    // windows-sys exposes WM_MOUSELEAVE under its optional UI Controls feature.
    const WM_MOUSELEAVE: u32 = 0x02A3;
    const REFRESH_OPACITY: u32 = WM_APP + 73;
    const SYNC_BOUNDS: u32 = WM_APP + 74;
    const DIMMED: f32 = 0.55;

    #[derive(Clone, Copy)]
    struct MiniWindow {
        hwnd: HWND,
        placement: WINDOWPLACEMENT,
        style: isize,
        had_layered_style: bool,
        desired_height: f32,
        hovered: bool,
        tracking_nonclient: Option<bool>,
        opaque: Option<bool>,
        opacity_update_pending: bool,
    }

    thread_local! {
        static MINI_WINDOW: Cell<Option<MiniWindow>> = const { Cell::new(None) };
    }

    pub(crate) fn enter(window: &mut Window, cx: &mut App) {
        with_native_window(window, cx, |hwnd| {
            if let Err(error) = enter_native(hwnd) {
                eprintln!("无法调整简洁模式窗口：{error}");
            }
        });
    }

    pub(crate) fn leave(window: &mut Window, cx: &mut App) {
        with_native_window(window, cx, leave_native);
    }

    pub(crate) fn resize(window: &mut Window, cx: &mut App, height: Pixels) {
        let height = f32::from(height).clamp(MIN_HEIGHT, MAX_HEIGHT);
        with_native_window(window, cx, move |hwnd| {
            if let Some(state) = change_state(hwnd, |state| state.desired_height = height) {
                resize_native(hwnd, state.desired_height);
            }
        });
    }

    // SetWindowPos and ShowWindow dispatch GPUI callbacks synchronously. Defer
    // these calls until the current App and Window borrows have been released.
    fn with_native_window(window: &Window, cx: &App, task: impl FnOnce(HWND) + 'static) {
        let mut window = window.to_async(cx);
        cx.foreground_executor()
            .spawn(async move {
                if let Ok(Some(hwnd)) = window.update(|window, _| {
                    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
                        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
                        _ => None,
                    }
                }) && unsafe { IsWindow(hwnd) } != 0
                {
                    task(hwnd);
                }
            })
            .detach();
    }

    fn state(hwnd: HWND) -> Option<MiniWindow> {
        MINI_WINDOW.get().filter(|state| state.hwnd == hwnd)
    }

    fn change_state(hwnd: HWND, change: impl FnOnce(&mut MiniWindow)) -> Option<MiniWindow> {
        let mut state = state(hwnd)?;
        change(&mut state);
        MINI_WINDOW.set(Some(state));
        Some(state)
    }

    fn enter_native(hwnd: HWND) -> io::Result<()> {
        if state(hwnd).is_some() {
            return Ok(());
        }
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        unsafe {
            if GetWindowPlacement(hwnd, &mut placement) == 0 {
                return Err(io::Error::last_os_error());
            }
            if IsZoomed(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let extended = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            if SetWindowSubclass(hwnd, Some(window_message), SUBCLASS_ID, 0) == 0 {
                SetWindowPlacement(hwnd, &placement);
                return Err(io::Error::other("无法监听简洁模式窗口事件"));
            }
            MINI_WINDOW.set(Some(MiniWindow {
                hwnd,
                placement,
                style,
                had_layered_style: extended & WS_EX_LAYERED as isize != 0,
                desired_height: MIN_HEIGHT,
                hovered: false,
                tracking_nonclient: None,
                opaque: None,
                opacity_update_pending: false,
            }));

            SetLastError(0);
            if SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                style & !((WS_THICKFRAME | WS_MAXIMIZEBOX) as isize),
            ) == 0
                && GetLastError() != 0
            {
                let error = io::Error::last_os_error();
                leave_native(hwnd);
                return Err(error);
            }
            set_border_color(hwnd, DWMWA_COLOR_NONE);
            apply_frame(hwnd);
            resize_native(hwnd, MIN_HEIGHT);
            queue_opacity_update(hwnd);
        }
        Ok(())
    }

    fn leave_native(hwnd: HWND) {
        let Some(state) = state(hwnd) else {
            return;
        };
        MINI_WINDOW.set(None);
        unsafe {
            RemoveWindowSubclass(hwnd, Some(window_message), SUBCLASS_ID);
            if let Err(error) = set_opacity(hwnd, 1.0, state.had_layered_style) {
                eprintln!("无法还原主窗口透明度：{error}");
            }
            set_border_color(hwnd, DWMWA_COLOR_DEFAULT);
            SetWindowLongPtrW(hwnd, GWL_STYLE, state.style);
            apply_frame(hwnd);
            SetWindowPlacement(hwnd, &state.placement);
        }
    }

    fn set_border_color(hwnd: HWND, color: u32) {
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                ptr::from_ref(&color).cast(),
                size_of::<u32>() as u32,
            );
        }
    }

    fn apply_frame(hwnd: HWND) {
        unsafe {
            SetWindowPos(
                hwnd,
                ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
    }

    fn device_pixels(hwnd: HWND, logical_pixels: f32) -> i32 {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        (logical_pixels * if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }).round() as i32
    }

    fn outer_size(hwnd: HWND, height: f32) -> Option<(i32, i32)> {
        let mut outer = RECT::default();
        let mut client = RECT::default();
        unsafe {
            if GetWindowRect(hwnd, &mut outer) == 0 || GetClientRect(hwnd, &mut client) == 0 {
                return None;
            }
        }
        Some((
            device_pixels(hwnd, WIDTH) + outer.right - outer.left - client.right,
            device_pixels(hwnd, height) + outer.bottom - outer.top - client.bottom,
        ))
    }

    fn resize_native(hwnd: HWND, height: f32) {
        unsafe {
            let mut client = RECT::default();
            if IsIconic(hwnd) == 0
                && GetClientRect(hwnd, &mut client) != 0
                && (client.right != device_pixels(hwnd, WIDTH)
                    || client.bottom != device_pixels(hwnd, height))
                && let Some((width, height)) = outer_size(hwnd, height)
            {
                SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    0,
                    0,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
                );
                queue_opacity_update(hwnd);
            }
        }
    }

    fn pointer_window(hwnd: HWND) -> Option<POINT> {
        let mut point = POINT::default();
        unsafe {
            if IsWindowVisible(hwnd) == 0 || GetCursorPos(&mut point) == 0 {
                return None;
            }
            let target = WindowFromPoint(point);
            (target == hwnd || GetAncestor(target, GA_ROOT) == hwnd).then_some(point)
        }
    }

    fn track_pointer(hwnd: HWND, nonclient: bool) {
        if state(hwnd).is_none_or(|state| state.tracking_nonclient == Some(nonclient)) {
            return;
        }
        let mut track = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE | if nonclient { TME_NONCLIENT } else { 0 },
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        if unsafe { TrackMouseEvent(&mut track) } != 0 {
            change_state(hwnd, |state| state.tracking_nonclient = Some(nonclient));
        }
    }

    fn queue_opacity_update(hwnd: HWND) {
        if state(hwnd).is_some_and(|state| !state.opacity_update_pending)
            && unsafe { PostMessageW(hwnd, REFRESH_OPACITY, 0, 0) } != 0
        {
            change_state(hwnd, |state| state.opacity_update_pending = true);
        }
    }

    fn update_opacity(hwnd: HWND) {
        let Some(previous) = change_state(hwnd, |state| state.opacity_update_pending = false)
        else {
            return;
        };
        let pointer = pointer_window(hwnd);
        let hovered = pointer.is_some();
        if let Some(point) = pointer
            && !previous.hovered
            && previous.tracking_nonclient.is_none()
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;
            let packed = ((point.y as u16 as u32) << 16) | point.x as u16 as u32;
            let area = unsafe { SendMessageW(hwnd, WM_NCHITTEST, 0, packed as LPARAM) };
            track_pointer(hwnd, area != HTCLIENT as LRESULT);
        }
        change_state(hwnd, |state| state.hovered = hovered);
        let is_active = unsafe { GetForegroundWindow() == hwnd };
        let opaque = is_active || hovered;
        if previous.opaque != Some(opaque) {
            match set_opacity(
                hwnd,
                if opaque { 1.0 } else { DIMMED },
                previous.had_layered_style,
            ) {
                Ok(()) => {
                    change_state(hwnd, |state| state.opaque = Some(opaque));
                }
                Err(error) => eprintln!("无法调整简洁模式透明度：{error}"),
            }
        }
    }

    fn set_opacity(hwnd: HWND, opacity: f32, had_layered_style: bool) -> Result<(), String> {
        use windows::Win32::Foundation::HWND as CompositionHwnd;
        if gpui_renderer_d3d11::set_window_opacity(CompositionHwnd(hwnd), opacity)
            .map_err(|error| error.to_string())?
        {
            return Ok(());
        }

        // GPUI can be run without DirectComposition. Such windows use the
        // native redirection bitmap and can apply ordinary layered alpha.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            if opacity < 1.0 && style & WS_EX_LAYERED as isize == 0 {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
            }
            if opacity < 1.0 || style & WS_EX_LAYERED as isize != 0 {
                let result =
                    SetLayeredWindowAttributes(hwnd, 0, (opacity * 255.0).round() as u8, LWA_ALPHA);
                if result == 0 {
                    return Err(io::Error::last_os_error().to_string());
                }
                if opacity == 1.0 && !had_layered_style {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !(WS_EX_LAYERED as isize));
                }
            }
        }
        Ok(())
    }

    unsafe extern "system" fn window_message(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        subclass_id: usize,
        _: usize,
    ) -> LRESULT {
        if message == WM_NCDESTROY {
            unsafe { RemoveWindowSubclass(hwnd, Some(window_message), subclass_id) };
            if state(hwnd).is_some() {
                MINI_WINDOW.set(None);
            }
        }
        let Some(mini) = state(hwnd) else {
            return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        };
        match message {
            REFRESH_OPACITY => {
                update_opacity(hwnd);
                return 0;
            }
            SYNC_BOUNDS => {
                if let Some(state) = state(hwnd) {
                    resize_native(hwnd, state.desired_height);
                }
                return 0;
            }
            WM_SYSCOMMAND if matches!((wparam as u32) & 0xfff0, SC_SIZE | SC_MAXIMIZE) => return 0,
            WM_NCLBUTTONDBLCLK if wparam == HTCAPTION as WPARAM => return 0,
            _ => {}
        }

        let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        match message {
            WM_GETMINMAXINFO if lparam != 0 => {
                let limits = unsafe { &mut *(lparam as *mut MINMAXINFO) };
                let width = device_pixels(hwnd, WIDTH);
                limits.ptMinTrackSize = POINT {
                    x: width,
                    y: device_pixels(hwnd, MIN_HEIGHT),
                };
                limits.ptMaxTrackSize = POINT {
                    x: width,
                    y: device_pixels(hwnd, MAX_HEIGHT),
                };
            }
            WM_NCHITTEST
                if matches!(
                    result as u32,
                    HTLEFT
                        | HTRIGHT
                        | HTTOP
                        | HTBOTTOM
                        | HTTOPLEFT
                        | HTTOPRIGHT
                        | HTBOTTOMLEFT
                        | HTBOTTOMRIGHT
                ) =>
            {
                return HTCLIENT as LRESULT;
            }
            WM_ACTIVATE | WM_SHOWWINDOW => queue_opacity_update(hwnd),
            WM_WINDOWPOSCHANGED if lparam != 0 && !mini.hovered => {
                let position = unsafe { &*(lparam as *const WINDOWPOS) };
                if position.flags & SWP_NOZORDER == 0 {
                    queue_opacity_update(hwnd);
                }
            }
            WM_WINDOWPOSCHANGING if lparam != 0 && unsafe { IsIconic(hwnd) } == 0 => {
                let position = unsafe { &mut *(lparam as *mut WINDOWPOS) };
                if position.flags & SWP_NOSIZE == 0
                    && let Some((width, height)) = outer_size(hwnd, mini.desired_height)
                {
                    position.cx = width;
                    position.cy = height;
                }
            }
            WM_DPICHANGED | WM_SIZE
                if message == WM_DPICHANGED || wparam == SIZE_RESTORED as WPARAM =>
            {
                unsafe { PostMessageW(hwnd, SYNC_BOUNDS, 0, 0) };
            }
            WM_MOUSEMOVE | WM_NCMOUSEMOVE => {
                track_pointer(hwnd, message == WM_NCMOUSEMOVE);
                if state(hwnd).is_some_and(|state| !state.hovered) {
                    queue_opacity_update(hwnd);
                }
            }
            WM_MOUSELEAVE | WM_NCMOUSELEAVE => {
                let nonclient = message == WM_NCMOUSELEAVE;
                change_state(hwnd, |state| {
                    if state.tracking_nonclient == Some(nonclient) {
                        state.tracking_nonclient = None;
                    }
                });
                queue_opacity_update(hwnd);
            }
            _ => {}
        }
        result
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use super::*;
    use gpui::{Size, px, size};
    use std::cell::Cell;

    thread_local! {
        static MAIN_SIZE: Cell<Option<Size<Pixels>>> = const { Cell::new(None) };
    }

    pub(crate) fn enter(window: &mut Window, cx: &mut App) {
        MAIN_SIZE.set(Some(window.viewport_size()));
        resize(window, cx, px(MIN_HEIGHT));
    }

    pub(crate) fn leave(window: &mut Window, _: &mut App) {
        if let Some(main_size) = MAIN_SIZE.take() {
            window.resize(main_size);
        }
    }

    pub(crate) fn resize(window: &mut Window, _: &mut App, height: Pixels) {
        window.resize(size(
            px(WIDTH),
            px(f32::from(height).clamp(MIN_HEIGHT, MAX_HEIGHT)),
        ));
    }
}

pub(super) use platform::{enter, leave, resize};
