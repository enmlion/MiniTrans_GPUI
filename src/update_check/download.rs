use std::{
    fs,
    io::{Read, Write},
    time::Duration,
};

use reqwest::{StatusCode, Url, blocking::Client, redirect::Policy};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tempfile::TempPath;

const MIN_SIZE: u64 = 64 * 1024;
const MAX_SIZE: u64 = 512 * 1024 * 1024;
const SIZE_ERROR: &str = "安装包大小异常或下载不完整，请重试";
const FILE_ERROR: &str = "无法保存安装包，请检查临时目录权限和磁盘空间";

#[derive(Deserialize)]
pub(super) struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    state: Option<String>,
    size: Option<u64>,
    digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstallerAsset {
    url: String,
    size: Option<u64>,
    sha256: Option<String>,
}

pub(super) fn select_installer(
    repo: &str,
    tag: &str,
    version: &Version,
    assets: Vec<ReleaseAsset>,
) -> Option<InstallerAsset> {
    let preferred = format!("minitrans-setup-{version}.exe");
    let preferred_v = format!("minitrans-setup-v{version}.exe");
    let mut setup = None;
    let mut fallback = None;
    for asset in assets {
        let name = asset.name.to_ascii_lowercase();
        if !name.ends_with(".exe")
            || name.len() == ".exe".len()
            || name.contains(['/', '\\', '%', '?', '#', ':'])
            || name.chars().any(char::is_control)
            || asset
                .state
                .as_deref()
                .is_some_and(|state| state != "uploaded")
            || asset
                .size
                .is_some_and(|size| !(MIN_SIZE..=MAX_SIZE).contains(&size))
        {
            continue;
        }
        // Compare before URL parsing so normalized path components cannot hide a mismatch.
        let expected = format!(
            "https://github.com/{repo}/releases/download/{tag}/{}",
            asset.name
        );
        let supplied = asset
            .browser_download_url
            .replace("%2B", "+")
            .replace("%2b", "+");
        if supplied != expected && !Url::parse(&expected).is_ok_and(|url| supplied == url.as_str())
        {
            continue;
        }
        let sha256 = match asset.digest {
            Some(digest) => {
                let Some(hex) = digest.strip_prefix("sha256:") else {
                    continue;
                };
                if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    continue;
                }
                Some(hex.to_ascii_lowercase())
            }
            None => None,
        };
        let installer = InstallerAsset {
            url: asset.browser_download_url,
            size: asset.size,
            sha256,
        };
        if name == preferred || name == preferred_v {
            return Some(installer);
        }
        if let Some(label) = name
            .trim_end_matches(".exe")
            .strip_prefix("minitrans-setup-")
        {
            // Architecture suffixes such as "-x64" are not part of the numeric version.
            let numeric = label
                .split(['-', '_', '+', ' '])
                .find_map(|part| super::tag_version(part).ok());
            if let Some(found) = numeric
                && (found.major, found.minor, found.patch)
                    != (version.major, version.minor, version.patch)
            {
                continue;
            }
            setup.get_or_insert(installer);
        } else {
            fallback.get_or_insert(installer);
        }
    }
    setup.or(fallback)
}

fn allowed_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}

pub(crate) fn download_installer(
    asset: &InstallerAsset,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<TempPath, &'static str> {
    let client = Client::builder()
        .user_agent(concat!("MiniTrans/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(300))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() <= 4 && allowed_redirect(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| "无法初始化下载服务")?;
    let response = client
        .get(&asset.url)
        .send()
        .map_err(|_| "下载失败，请检查网络后重试")?;
    if response.status() != StatusCode::OK {
        return Err("无法获取安装包，请重新检查更新");
    }
    let length = response.content_length();
    let directory = std::env::temp_dir().join("MiniTrans_GPUI").join("update");
    fs::create_dir_all(&directory).map_err(|_| FILE_ERROR)?;
    let mut file = tempfile::Builder::new()
        .prefix("MiniTrans-")
        .suffix(".exe")
        .tempfile_in(directory)
        .map_err(|_| FILE_ERROR)?;
    stream_installer(response, &mut file, asset, length, progress)?;
    file.as_file().sync_all().map_err(|_| FILE_ERROR)?;
    Ok(file.into_temp_path())
}

fn stream_installer(
    mut input: impl Read,
    mut output: impl Write,
    asset: &InstallerAsset,
    content_length: Option<u64>,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<(), &'static str> {
    let total = asset.size.or(content_length);
    if total.is_some_and(|size| !(MIN_SIZE..=MAX_SIZE).contains(&size))
        || matches!((asset.size, content_length), (Some(a), Some(b)) if a != b)
    {
        return Err(SIZE_ERROR);
    }
    progress(0, total);
    let mut signature = [0; 2];
    input.read_exact(&mut signature).map_err(|_| SIZE_ERROR)?;
    if &signature != b"MZ" {
        return Err("安装包格式不正确，请重新检查更新");
    }
    output.write_all(&signature).map_err(|_| FILE_ERROR)?;
    let mut downloaded = signature.len() as u64;
    let mut hash = Sha256::new();
    hash.update(signature);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = input.read(&mut buffer).map_err(|_| "下载中断，请重试")?;
        if count == 0 {
            break;
        }
        let chunk = &buffer[..count];
        downloaded += count as u64;
        if downloaded > total.unwrap_or(MAX_SIZE) {
            return Err(SIZE_ERROR);
        }
        output.write_all(chunk).map_err(|_| FILE_ERROR)?;
        hash.update(chunk);
        progress(downloaded, total);
    }
    if downloaded < MIN_SIZE || total.is_some_and(|size| size != downloaded) {
        return Err(SIZE_ERROR);
    }
    if let Some(expected) = &asset.sha256
        && format!("{:x}", hash.finalize()) != *expected
    {
        return Err("安装包 SHA-256 校验失败，请重新下载");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> ReleaseAsset {
        ReleaseAsset {
            name: name.to_owned(),
            browser_download_url: format!(
                "https://github.com/org/app/releases/download/v1.2.3/{name}"
            ),
            state: Some("uploaded".into()),
            size: None,
            digest: None,
        }
    }

    fn select(assets: Vec<ReleaseAsset>) -> Option<InstallerAsset> {
        select_installer("org/app", "v1.2.3", &Version::new(1, 2, 3), assets)
    }

    #[test]
    fn prefers_matching_setup_then_other_executable() {
        let setup = "MiniTrans-Setup-1.2.3.exe";
        let selected = select(vec![
            asset("portable.exe"),
            asset("MiniTrans-Setup-Windows.exe"),
            asset(setup),
        ])
        .unwrap();
        assert!(selected.url.ends_with(setup));
        for variant in [
            "MiniTrans-Setup-1.2.3-x64.exe",
            "MiniTrans-Setup-v1.2.3_x64.exe",
            "MiniTrans-Setup-Windows.exe",
        ] {
            let selected = select(vec![asset("portable.exe"), asset(variant)]).unwrap();
            assert!(selected.url.ends_with(variant));
        }
        assert!(select(vec![asset("_app@x64~1.exe")]).is_some());
        let mut localized = asset("更新.exe");
        localized.browser_download_url = localized
            .browser_download_url
            .replace("更新", "%E6%9B%B4%E6%96%B0");
        assert!(select(vec![localized]).is_some());
        assert!(select(vec![asset("archive.zip"), asset("portable.EXE")]).is_some());
        assert!(
            select(vec![
                asset("MiniTrans-Setup-1.2.2.exe"),
                asset("MiniTrans-Setup-v1.2.4-x64.exe"),
                asset("archive.zip")
            ])
            .is_none()
        );
    }

    #[test]
    fn rejects_mismatched_urls_paths_and_untrusted_redirects() {
        for (original, replacement) in [
            ("https:", "http:"),
            ("github.com", "github.com.example.org"),
            ("org/app", "org/other"),
            ("v1.2.3", "v1.2.4"),
            ("app.exe", "other.exe"),
        ] {
            let mut candidate = asset("app.exe");
            candidate.browser_download_url = candidate
                .browser_download_url
                .replace(original, replacement);
            assert!(select(vec![candidate]).is_none());
        }
        assert!(select(vec![asset("../app.exe"), asset("%2Fapp.exe")]).is_none());
        assert!(allowed_redirect(
            &Url::parse("https://release-assets.githubusercontent.com/file").unwrap()
        ));
        for url in [
            "http://objects.githubusercontent.com/file",
            "https://objects.githubusercontent.com.example.org/file",
            "https://objects.githubusercontent.com:9090/file",
        ] {
            assert!(!allowed_redirect(&Url::parse(url).unwrap()));
        }
    }

    #[test]
    fn validates_stream_length_signature_and_digest() {
        let mut data = vec![0; MIN_SIZE as usize + 10];
        data[..2].copy_from_slice(b"MZ");
        let length = data.len() as u64;
        let mut candidate = asset("app.exe");
        candidate.size = Some(length);
        candidate.digest = Some(format!("sha256:{:x}", Sha256::digest(&data)));
        let installer = select(vec![candidate]).unwrap();
        let mut output = Vec::new();
        let mut last = None;
        stream_installer(&data[..], &mut output, &installer, None, |bytes, total| {
            last = Some((bytes, total))
        })
        .unwrap();
        assert_eq!(output, data);
        assert_eq!(last, Some((length, Some(length))));
        let verify = |bytes: &[u8], size| {
            stream_installer(bytes, std::io::sink(), &installer, size, |_, _| {})
        };
        assert!(verify(&data, Some(length + 1)).is_err());
        assert!(verify(&data[..data.len() - 1], None).is_err());
        data[3] = 1;
        assert!(verify(&data, None).unwrap_err().contains("SHA-256"));
        data[0] = 0;
        assert!(verify(&data, None).unwrap_err().contains("格式"));
    }
}
