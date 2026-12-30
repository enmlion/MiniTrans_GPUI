use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            CreateIconFromResourceEx, DestroyIcon, HICON, ICON_SMALL, LR_DEFAULTCOLOR, SM_CXSMICON,
            SM_CYSMICON, SendMessageW, WM_NCDESTROY, WM_SETICON,
        },
    },
};

const ICON_FILE: &[u8] = include_bytes!("../assets/minitrans.ico");
const ICON_SUBCLASS_ID: usize = 1;

pub(crate) fn set(window: &Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as HWND;

    let mut existing_icon = 0;
    // GPUI calls this on the HWND's owning thread and keeps the window alive for this borrow.
    unsafe {
        if GetWindowSubclass(
            hwnd,
            Some(icon_subclass),
            ICON_SUBCLASS_ID,
            &mut existing_icon,
        ) != 0
        {
            return;
        }

        let dpi = GetDpiForWindow(hwnd).max(96);
        let width = GetSystemMetricsForDpi(SM_CXSMICON, dpi);
        let height = GetSystemMetricsForDpi(SM_CYSMICON, dpi);
        let Some(frame) = icon_frame(width.max(height)) else {
            return;
        };

        // Win32 requires the image data to begin at a DWORD-aligned address.
        let mut aligned_frame = vec![0u32; frame.len().div_ceil(4)];
        let pixels = aligned_frame.as_mut_ptr().cast::<u8>();
        std::ptr::copy_nonoverlapping(frame.as_ptr(), pixels, frame.len());
        let icon = CreateIconFromResourceEx(
            pixels,
            frame.len() as u32,
            1,
            0x0003_0000,
            width,
            height,
            LR_DEFAULTCOLOR,
        );
        if icon.is_null() {
            return;
        }
        if SetWindowSubclass(hwnd, Some(icon_subclass), ICON_SUBCLASS_ID, icon as usize) == 0 {
            DestroyIcon(icon);
            return;
        }
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, icon as LPARAM);
    }
}

fn icon_frame(size: i32) -> Option<&'static [u8]> {
    let count = u16::from_le_bytes(ICON_FILE.get(4..6)?.try_into().ok()?) as usize;
    // The bundled ICO stores square frames in ascending size order. Zero represents 256 px.
    let entries = ICON_FILE.get(6..6 + count * 16)?;
    let entry = entries
        .chunks_exact(16)
        .find(|entry| entry[0] == 0 || i32::from(entry[0]) >= size)
        .or_else(|| entries.chunks_exact(16).last())?;
    let len = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
    let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
    ICON_FILE.get(offset..offset.checked_add(len)?)
}

unsafe extern "system" fn icon_subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass_id: usize,
    icon: usize,
) -> LRESULT {
    // Release our icon after GPUI and Windows finish handling native destruction.
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(icon_subclass), subclass_id);
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            DestroyIcon(icon as HICON);
            return result;
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}
