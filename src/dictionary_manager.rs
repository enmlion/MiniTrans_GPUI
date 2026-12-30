use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const DOWNLOAD_URL: &str =
    "https://github.com/skywind3000/ECDICT/releases/download/1.0.28/ecdict-sqlite-28.zip";
const CANCELLED: &str = "下载已取消。";

#[derive(Clone, Debug)]
pub struct Status {
    pub path: String,
    pub cache_available: bool,
}

pub fn import(path: &str) -> Result<Status, String> {
    let source = Path::new(path.trim().trim_matches('"'));
    let path = crate::dictionary::validate_and_install(source, || Ok(()), || {})?;
    Ok(installed_status(path))
}

pub fn download_import(
    cancelled: Arc<AtomicBool>,
    progress: impl Fn(&str, u8, u64, Option<u64>) + Send + Sync + 'static,
) -> Result<Status, String> {
    check_cancelled(&cancelled)?;
    let temp_root = std::env::temp_dir();
    crate::dictionary::reject_legacy_cache_path(&temp_root)?;
    let temp = tempfile::Builder::new()
        .prefix("minitrans-ecdict-")
        .tempdir_in(temp_root)
        .map_err(|error| format!("无法创建临时下载目录：{error}"))?;
    let archive_path = temp.path().join("ecdict.zip");
    let database_path = temp.path().join("ecdict.db");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "无法初始化 ECDICT 下载任务。")?;
    let (downloaded, total) =
        runtime.block_on(download_archive(&archive_path, &cancelled, &progress))?;

    check_cancelled(&cancelled)?;
    progress("extracting", 85, 0, None);
    extract_database(&archive_path, &database_path, &cancelled, &progress)?;

    check_cancelled(&cancelled)?;
    progress("validating", 93, downloaded, total);
    let path = crate::dictionary::validate_and_install(
        &database_path,
        || check_cancelled(&cancelled),
        || progress("installing", 98, downloaded, total),
    )?;
    progress("complete", 100, downloaded, total);
    Ok(installed_status(path))
}

pub fn cancel(cancelled: &AtomicBool) {
    cancelled.store(true, Ordering::Release);
}

async fn download_archive(
    archive_path: &Path,
    cancelled: &AtomicBool,
    progress: &impl Fn(&str, u8, u64, Option<u64>),
) -> Result<(u64, Option<u64>), String> {
    let client = reqwest::Client::builder()
        .user_agent("MiniTrans/0.1 ECDICT downloader")
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "无法初始化下载连接。")?;
    progress("downloading", 0, 0, None);
    let mut response = tokio::select! {
        result = client.get(DOWNLOAD_URL).send() => result.map_err(|_| "连接 ECDICT 下载源失败。")?,
        _ = wait_for_cancellation(cancelled) => return Err(CANCELLED.into()),
    };
    if !response.status().is_success() {
        return Err(format!("ECDICT 下载源返回错误 {}。", response.status()));
    }

    let total = response.content_length();
    let mut output =
        File::create(archive_path).map_err(|error| format!("无法创建临时压缩包：{error}"))?;
    let mut downloaded = 0_u64;
    loop {
        let chunk = tokio::select! {
            result = response.chunk() => result.map_err(|_| "ECDICT 下载中断。")?,
            _ = wait_for_cancellation(cancelled) => return Err(CANCELLED.into()),
        };
        let Some(chunk) = chunk else { break };
        output
            .write_all(&chunk)
            .map_err(|error| format!("写入临时压缩包失败：{error}"))?;
        downloaded += chunk.len() as u64;
        let percent = total
            .filter(|size| *size > 0)
            .map(|size| (downloaded.saturating_mul(85) / size).min(85) as u8)
            .unwrap_or(0);
        progress("downloading", percent, downloaded, total);
    }
    output
        .sync_all()
        .map_err(|error| format!("同步压缩包失败：{error}"))?;
    Ok((downloaded, total))
}

fn extract_database(
    archive_path: &Path,
    database_path: &Path,
    cancelled: &AtomicBool,
    progress: &impl Fn(&str, u8, u64, Option<u64>),
) -> Result<(), String> {
    let file =
        File::open(archive_path).map_err(|error| format!("无法打开已下载压缩包：{error}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| format!("ECDICT ZIP 文件无效：{error}"))?;
    let index = (0..archive.len())
        .find(|index| {
            archive
                .by_index(*index)
                .map(|entry| !entry.is_dir() && entry.name().to_ascii_lowercase().ends_with(".db"))
                .unwrap_or(false)
        })
        .ok_or("压缩包中没有找到 .db 数据库文件。")?;
    let mut entry = archive
        .by_index(index)
        .map_err(|error| format!("无法读取压缩包中的数据库：{error}"))?;
    let total = entry.size();
    let mut output =
        File::create(database_path).map_err(|error| format!("无法创建临时数据库文件：{error}"))?;
    let mut extracted = 0_u64;
    let mut buffer = vec![0_u8; 128 * 1024];
    loop {
        check_cancelled(cancelled)?;
        let count = entry
            .read(&mut buffer)
            .map_err(|error| format!("解压 ECDICT 数据库失败：{error}"))?;
        if count == 0 {
            break;
        }
        output
            .write_all(&buffer[..count])
            .map_err(|error| format!("写入解压数据库失败：{error}"))?;
        extracted += count as u64;
        let percent = 85 + (extracted.saturating_mul(8) / total.max(1)).min(8) as u8;
        progress("extracting", percent, extracted, Some(total));
    }
    output
        .sync_all()
        .map_err(|error| format!("同步解压数据库失败：{error}"))?;
    Ok(())
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    Ok(())
}

async fn wait_for_cancellation(cancelled: &AtomicBool) {
    while !cancelled.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn installed_status(path: PathBuf) -> Status {
    Status {
        path: path.display().to_string(),
        cache_available: crate::explanation_cache::cache_available(),
    }
}
