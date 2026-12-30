#![cfg(target_os = "windows")]

use std::{
    ptr,
    sync::{Mutex, OnceLock},
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0},
    System::Threading::{CreateEventW, CreateMutexW, INFINITE, SetEvent, WaitForMultipleObjects},
};

// Local\ scopes the lock and wake event to the interactive Windows user session.
const MUTEX_NAME: &str = "Local\\MiniTrans_GPUI_SingleInstance_v1";
const WAKE_EVENT_NAME: &str = "Local\\MiniTrans_GPUI_SingleInstance_Wake_v1";

static WAKE_EVENT: OnceLock<isize> = OnceLock::new();
static WAKE_LISTENER: OnceLock<Mutex<Option<WakeListener>>> = OnceLock::new();

pub(crate) struct InstanceGuard {
    mutex: HANDLE,
    wake_event: HANDLE,
}

struct WakeListener {
    stop_event: isize,
    thread: JoinHandle<()>,
}

pub(crate) fn acquire() -> Result<Option<InstanceGuard>, String> {
    // Publish the wake event before the mutex so every process that observes an
    // existing mutex can already signal the primary instance.
    let wake_event_name = wide(WAKE_EVENT_NAME);
    let wake_event = unsafe { CreateEventW(ptr::null(), 0, 0, wake_event_name.as_ptr()) };
    if wake_event.is_null() {
        return Err(format!(
            "无法创建单实例唤起事件：{}",
            std::io::Error::last_os_error()
        ));
    }

    let mutex_name = wide(MUTEX_NAME);
    let mutex = unsafe { CreateMutexW(ptr::null(), 0, mutex_name.as_ptr()) };
    if mutex.is_null() {
        unsafe { CloseHandle(wake_event) };
        return Err(format!(
            "无法创建单实例互斥体：{}",
            std::io::Error::last_os_error()
        ));
    }

    if unsafe { windows_sys::Win32::Foundation::GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            SetEvent(wake_event);
            CloseHandle(mutex);
            CloseHandle(wake_event);
        }
        return Ok(None);
    }

    let _ = WAKE_EVENT.set(wake_event as isize);
    Ok(Some(InstanceGuard { mutex, wake_event }))
}

pub(crate) fn start_listener() -> Result<(), String> {
    let listener_slot = WAKE_LISTENER.get_or_init(|| Mutex::new(None));
    let mut listener = listener_slot
        .lock()
        .map_err(|_| "单实例唤起监听状态不可用".to_owned())?;
    if listener.is_some() {
        return Ok(());
    }

    let wake_event = WAKE_EVENT
        .get()
        .copied()
        .ok_or_else(|| "单实例唤起事件尚未初始化".to_owned())?;
    let stop_event = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
    if stop_event.is_null() {
        return Err(format!(
            "无法创建单实例监听停止事件：{}",
            std::io::Error::last_os_error()
        ));
    }
    let stop_event_raw = stop_event as isize;

    let thread = match thread::Builder::new()
        .name("minitrans-instance-wake".into())
        .spawn(move || {
            let handles = [wake_event as HANDLE, stop_event_raw as HANDLE];
            loop {
                let result = unsafe {
                    WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE)
                };
                if result == WAIT_OBJECT_0 {
                    crate::tray::request_restore();
                } else {
                    break;
                }
            }
        }) {
        Ok(thread) => thread,
        Err(error) => {
            unsafe { CloseHandle(stop_event_raw as HANDLE) };
            return Err(format!("无法启动单实例唤起监听：{error}"));
        }
    };

    *listener = Some(WakeListener {
        stop_event: stop_event_raw,
        thread,
    });
    Ok(())
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if let Some(listener_slot) = WAKE_LISTENER.get()
            && let Ok(mut listener) = listener_slot.lock()
            && let Some(listener) = listener.take()
        {
            unsafe { SetEvent(listener.stop_event as HANDLE) };
            let _ = listener.thread.join();
            unsafe { CloseHandle(listener.stop_event as HANDLE) };
        }
        unsafe {
            CloseHandle(self.wake_event);
            CloseHandle(self.mutex);
        }
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
