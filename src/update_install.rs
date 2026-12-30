#[cfg(target_os = "windows")]
pub(crate) fn launch(mut installer: tempfile::TempPath) -> Result<(), &'static str> {
    use crate::tray;
    use std::{
        hash::{BuildHasher, RandomState},
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::{self, Command},
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{CreateEventW, WaitForMultipleObjects},
    };

    let main_hwnd = tray::main_hwnd().ok_or("无法获取主窗口，请重启 MiniTrans 后重试")?;
    if !installer.is_absolute() || installer.extension().is_none_or(|ext| ext != "exe") {
        return Err("安装包路径无效，请重新下载");
    }

    let pid = process::id();
    let nonce = RandomState::new().hash_one(pid);
    let event_name: Vec<u16> = format!("Local\\MiniTrans_UpdateReady_{nonce:016x}\0")
        .encode_utf16()
        .collect();
    let event = unsafe { CreateEventW(ptr::null(), 1, 0, event_name.as_ptr()) };
    if event.is_null() {
        return Err("无法初始化更新，请稍后重试");
    }
    let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let ready = unsafe { OwnedHandle::from_raw_handle(event) };
    if already_running {
        return Err("更新正在进行中");
    }

    // Let Inno's loader handle elevation so it can relaunch as the original user.
    let child = Command::new(&installer)
        .args([
            "/SILENT",
            "/NORESTART",
            "/CLOSEAPPLICATIONS",
            "/NORESTARTAPPLICATIONS",
            "/MINITRANSUPDATE=1",
        ])
        .arg(format!("/MINITRANSPID={pid}"))
        .arg(format!("/MINITRANSEVENT={nonce:016x}"))
        .spawn()
        .map_err(|_| "无法启动安装程序，请稍后重试")?;

    // A successful spawn precedes UAC. Only PrepareToInstall signals readiness.
    let handles = [ready.as_raw_handle(), child.as_raw_handle()];
    match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 180_000) } {
        WAIT_OBJECT_0 => {
            installer.disable_cleanup(true);
            tray::request_quit(main_hwnd);
            Ok(())
        }
        result if result == WAIT_OBJECT_0 + 1 => Err("安装已取消或未能启动，请重试"),
        WAIT_TIMEOUT => Err("等待安装程序超时，请前往下载页面手动安装"),
        _ => Err("无法确认安装状态，请稍后重试"),
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn launch(_installer: tempfile::TempPath) -> Result<(), &'static str> {
    Err("当前系统暂不支持自动安装")
}
