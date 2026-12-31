use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::Mutex,
    time::Duration,
};

use reqwest::blocking::{Client, Response};
use semver::Version;
use serde::{Deserialize, Serialize};

mod download;
pub(crate) use download::{InstallerAsset, download_installer};

const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpdateState {
    Idle,
    Checking,
    Current,
    Available {
        version: String,
        summary: String,
        url: String,
        installer: Option<InstallerAsset>,
    },
    Failed,
    Unconfigured,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    body: Option<String>,
    html_url: String,
    draft: bool,
    prerelease: bool,
}

#[derive(Deserialize)]
struct LatestRelease {
    #[serde(flatten)]
    release: Release,
    #[serde(default)]
    assets: Vec<download::ReleaseAsset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct ReleaseNote {
    pub version: String,
    pub lines: Vec<NoteLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) enum NoteLine {
    Heading(String),
    Paragraph(String),
    Bullet { text: String, nested: bool },
}

fn tag_version(tag: &str) -> Result<Version, semver::Error> {
    Version::parse(tag.strip_prefix(['v', 'V']).unwrap_or(tag))
}

fn repository() -> Option<&'static str> {
    let path = env!("CARGO_PKG_REPOSITORY")
        .strip_prefix("https://github.com/")?
        .trim_end_matches('/');
    let (owner, name) = path.split_once('/')?;
    for part in [owner, name] {
        if matches!(part, "" | "." | "..")
            || !part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            return None;
        }
    }
    Some(path)
}

pub(crate) fn releases_url() -> Option<String> {
    repository().map(|repo| format!("https://github.com/{repo}/releases"))
}

pub(crate) fn initial_state() -> UpdateState {
    if repository().is_some() {
        UpdateState::Idle
    } else {
        UpdateState::Unconfigured
    }
}

// Called on the background executor only after the user requests a check.
pub(crate) fn check() -> UpdateState {
    let Some(repo) = repository() else {
        return UpdateState::Unconfigured;
    };
    let Ok(LatestRelease { release, assets }) = latest_release(repo) else {
        return UpdateState::Failed;
    };
    let tag = release.tag_name.trim();
    let (Ok(latest), Ok(current)) = (tag_version(tag), Version::parse(CURRENT_VERSION)) else {
        return UpdateState::Failed;
    };
    if !latest.cmp_precedence(&current).is_gt() {
        return UpdateState::Current;
    }

    // Only offer the release page for this exact repository and validated tag.
    let url = format!("https://github.com/{repo}/releases/tag/{tag}");
    if release.html_url.replace("%2B", "+").replace("%2b", "+") != url {
        return UpdateState::Failed;
    }
    UpdateState::Available {
        version: latest.to_string(),
        summary: release_summary(release.body.as_deref().unwrap_or_default()),
        url,
        installer: download::select_installer(repo, tag, &latest, assets),
    }
}

fn latest_release(repo: &str) -> Result<LatestRelease, reqwest::Error> {
    request_release(&release_client()?, repo, "/latest")?.json()
}

fn release_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .user_agent(concat!("MiniTrans/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

fn request_release(client: &Client, repo: &str, suffix: &str) -> Result<Response, reqwest::Error> {
    client
        .get(format!(
            "https://api.github.com/repos/{repo}/releases{suffix}"
        ))
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()?
        .error_for_status()
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct HistoryLoad {
    pub notes: Vec<ReleaseNote>,
    pub refresh_failed: bool,
}

const HISTORY_LIMIT: usize = 10;
const HISTORY_FORMAT: u8 = 2;

#[derive(Clone, Deserialize, Serialize)]
struct HistoryCache {
    #[serde(default)]
    format: u8,
    repository: String,
    attempted_version: String,
    history: HistoryLoad,
}

fn save_history(path: &Path, cache: &HistoryCache) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(&serde_json::to_vec(cache)?)?;
    staged.as_file().sync_all()?;
    staged.persist(path)?;
    Ok(())
}

// Serialized on background threads so concurrent opens share one attempt.
pub(crate) fn release_history(force_refresh: bool) -> HistoryLoad {
    static UNSAVED: Mutex<Option<HistoryCache>> = Mutex::new(None);
    let (Some(repo), Ok(current)) = (repository(), Version::parse(CURRENT_VERSION)) else {
        return HistoryLoad {
            notes: Vec::new(),
            refresh_failed: true,
        };
    };
    let path = crate::cache_storage::system_paths()
        .root
        .join("release_history.json");
    let mut unsaved = UNSAVED.lock().unwrap_or_else(|error| error.into_inner());
    load_history(&path, repo, &current, force_refresh, &mut unsaved, || {
        fetch_history(repo)
    })
}

fn load_history(
    path: &Path,
    repo: &str,
    current: &Version,
    force_refresh: bool,
    unsaved: &mut Option<HistoryCache>,
    fetch: impl FnOnce() -> Result<Vec<ReleaseNote>, ()>,
) -> HistoryLoad {
    let mut readable = true;
    let cached = unsaved.clone().or_else(|| match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).ok(),
        Err(error) => {
            readable = error.kind() == io::ErrorKind::NotFound;
            None
        }
    });
    let mut cache = cached
        .filter(|entry| entry.repository == repo)
        .unwrap_or_else(|| HistoryCache {
            format: HISTORY_FORMAT,
            repository: repo.to_owned(),
            attempted_version: String::new(),
            history: HistoryLoad::default(),
        });
    normalize_history(&mut cache.history.notes);
    let installed = current.to_string();
    if !force_refresh && cache.format == HISTORY_FORMAT && cache.attempted_version == installed {
        return cache.history;
    }
    cache.format = HISTORY_FORMAT;
    cache.attempted_version = installed;
    cache.history.refresh_failed = true;
    // Persist the attempt before going online, even if the process exits mid-request.
    if !force_refresh {
        if !readable || save_history(path, &cache).is_err() {
            return cache.history;
        }
        *unsaved = None;
    }
    if let Ok(notes) = fetch() {
        cache.history.notes = notes;
        cache.history.refresh_failed = false;
    } else if !force_refresh || !readable {
        return cache.history;
    }
    *unsaved = save_history(path, &cache).err().map(|_| cache.clone());
    cache.history
}

fn normalize_history(notes: &mut Vec<ReleaseNote>) {
    let mut entries = notes
        .drain(..)
        .filter_map(|mut note| {
            let version = tag_version(note.version.trim()).ok()?;
            if !version.pre.is_empty() {
                return None;
            }
            note.version = format!("v{version}");
            Some((version, note))
        })
        .collect::<Vec<_>>();
    entries.sort_by(|(left, _), (right, _)| right.cmp_precedence(left));
    entries.dedup_by(|(left, _), (right, _)| left.cmp_precedence(right).is_eq());
    notes.extend(
        entries
            .into_iter()
            .take(HISTORY_LIMIT)
            .map(|(_, note)| note),
    );
}

fn fetch_history(repo: &str) -> Result<Vec<ReleaseNote>, ()> {
    let client = release_client().map_err(|_| ())?;
    collect_history(|page| {
        // Link only indicates whether another page exists. Keep requests on this repository.
        let suffix = format!("?per_page={HISTORY_LIMIT}&page={page}");
        let response = request_release(&client, repo, &suffix).map_err(|_| ())?;
        let has_next = response
            .headers()
            .get_all(reqwest::header::LINK)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .any(|links| links.contains("rel=\"next\""));
        Ok((response.json().map_err(|_| ())?, has_next))
    })
}

fn collect_history(
    mut fetch_page: impl FnMut(usize) -> Result<(Vec<Release>, bool), ()>,
) -> Result<Vec<ReleaseNote>, ()> {
    let mut notes = Vec::new();
    let mut page = 1;
    loop {
        let (releases, has_next) = fetch_page(page)?;
        for release in releases {
            if release.draft || release.prerelease {
                continue;
            }
            let Ok(version) = tag_version(release.tag_name.trim()) else {
                continue;
            };
            notes.push(ReleaseNote {
                version: release.tag_name,
                lines: note_lines(release.body.as_deref().unwrap_or_default(), &version),
            });
        }
        normalize_history(&mut notes);
        if !has_next || notes.len() == HISTORY_LIMIT {
            return Ok(notes);
        }
        page += 1;
    }
}

fn note_lines(body: &str, version: &Version) -> Vec<NoteLine> {
    let mut lines = Vec::new();
    let version = version.to_string();
    for raw in body.lines() {
        let line = raw.trim();
        if matches!(line, "" | "---" | "***" | "___") {
            continue;
        }
        let heading = line.trim_start_matches('#');
        let is_heading = heading.len() < line.len() && heading.starts_with(char::is_whitespace);
        let bullet = line
            .strip_prefix(['-', '*', '+'])
            .and_then(|s| s.strip_prefix(' '));
        let content = if is_heading {
            heading
        } else {
            bullet.unwrap_or(line)
        };
        let text = content.replace("**", "").replace('`', "").trim().to_owned();
        if text.is_empty() {
            continue;
        }
        if is_heading {
            if text.contains("安装说明") {
                break;
            }
            if lines.is_empty() && text.contains(&version) {
                continue;
            }
            lines.push(NoteLine::Heading(text));
        } else if bullet.is_some() {
            lines.push(NoteLine::Bullet {
                text,
                nested: raw.starts_with(char::is_whitespace),
            });
        } else {
            lines.push(NoteLine::Paragraph(text));
        }
    }
    lines
}

fn release_summary(body: &str) -> String {
    let mut summary = String::new();
    for line in body.lines() {
        let line = line.trim_start();
        let heading = line.trim_start_matches('#');
        let content = if heading.starts_with(char::is_whitespace) {
            heading
        } else if let Some(item) = line.strip_prefix(['-', '*', '+'])
            && item.starts_with(char::is_whitespace)
        {
            item
        } else {
            line
        };
        let plain = content.replace("**", "").replace("__", "").replace('`', "");
        for word in plain.split_whitespace() {
            if !summary.is_empty() {
                summary.push(' ');
            }
            summary.push_str(word);
        }
    }
    if let Some((boundary, _)) = summary.char_indices().nth(96) {
        summary.truncate(boundary);
        summary.push('…');
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_summary_cleans_markdown_and_keeps_inline_symbols() {
        let body = concat!(
            "  ### **🚀 更新**\r\n\n- __修复__   `#123`\n",
            "  *\tMiniTrans-GPUI - 预览\n+ #007AFF C#\n-42 +1",
        );
        assert_eq!(
            release_summary(body),
            "🚀 更新 修复 #123 MiniTrans-GPUI - 预览 #007AFF C# -42 +1"
        );
    }

    #[test]
    fn release_summary_counts_characters_after_cleaning() {
        let text = "新".repeat(95);
        assert_eq!(
            release_summary(&format!("## **{text}🚀**")),
            format!("{text}🚀")
        );
        assert_eq!(
            release_summary(&format!("- __{text}🚀__ 多余")),
            format!("{text}🚀…")
        );
    }

    #[test]
    fn pages_until_ten_unique_stable_versions_and_keeps_empty_bodies() {
        let release = |tag: &str| Release {
            tag_name: tag.into(),
            body: None,
            html_url: String::new(),
            draft: false,
            prerelease: false,
        };
        let notes = collect_history(|page| match page {
            1 => Ok((
                vec![
                    release("1.2.0"),
                    release("v1.2.0"),
                    release("v1.10.0"),
                    release("v2.0.0-beta"),
                    release("invalid"),
                    Release {
                        draft: true,
                        ..release("3.0.0")
                    },
                    Release {
                        prerelease: true,
                        ..release("4.0.0")
                    },
                    release("v1.8.0"),
                    release("v1.7.0"),
                    release("1.6.0"),
                ],
                true,
            )),
            2 => Ok((
                ["1.9.0", "1.5.0", "1.4.0", "1.3.0", "1.1.0", "1.0.0"]
                    .into_iter()
                    .map(release)
                    .collect(),
                true,
            )),
            _ => panic!("unnecessary request"),
        })
        .unwrap();
        let versions: Vec<_> = notes.iter().map(|note| note.version.as_str()).collect();
        assert_eq!(
            versions,
            [
                "v1.10.0", "v1.9.0", "v1.8.0", "v1.7.0", "v1.6.0", "v1.5.0", "v1.4.0", "v1.3.0",
                "v1.2.0", "v1.1.0"
            ]
        );
        assert!(notes[0].lines.is_empty());
    }

    fn sample(version: &str) -> Vec<ReleaseNote> {
        vec![ReleaseNote {
            version: version.into(),
            lines: vec![NoteLine::Paragraph("正文".into())],
        }]
    }

    #[test]
    fn migrates_single_tag_cache_once_and_manual_refresh_replaces_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        let current = Version::new(1, 2, 0);
        let load = |force, fetch: fn() -> Result<Vec<ReleaseNote>, ()>| {
            load_history(&path, "owner/repo", &current, force, &mut None, fetch)
        };
        let legacy = serde_json::json!({
            "repository": "owner/repo", "attempted_version": "1.2.0",
            "history": {"notes": sample("v1.2.0"), "refresh_failed": false}
        });
        fs::write(&path, legacy.to_string()).unwrap();
        let failed = load(false, || Err(()));
        assert!(failed.refresh_failed);
        assert_eq!(failed.notes, sample("v1.2.0"));
        assert!(load(false, || panic!("repeated migration")).refresh_failed);
        let refreshed = load(true, || Ok(sample("v2.0.0")));
        assert!(!refreshed.refresh_failed);
        assert_eq!(refreshed.notes, sample("v2.0.0"));
        assert_eq!(
            load(false, || panic!("automatic retry")).notes,
            refreshed.notes
        );
        assert_eq!(load(true, || Ok(sample("v3.0.0"))).notes, sample("v3.0.0"));
        assert_eq!(load(true, || Err(())).notes, sample("v3.0.0"));
        let other = load_history(&path, "other/repo", &current, false, &mut None, || Err(()));
        assert!(other.notes.is_empty());
    }

    #[test]
    fn version_changes_refresh_once_and_downgrade_retains_newer_notes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        let load = |minor, fetch: fn() -> Result<Vec<ReleaseNote>, ()>| {
            load_history(
                &path,
                "owner/repo",
                &Version::new(1, minor, 0),
                false,
                &mut None,
                fetch,
            )
        };
        fs::write(&path, b"{").unwrap();
        assert_eq!(load(1, || Ok(sample("v1.1.0"))).notes, sample("v1.1.0"));
        assert_eq!(load(2, || Ok(sample("v1.2.0"))).notes, sample("v1.2.0"));
        let failed = load(1, || Err(()));
        assert!(failed.refresh_failed);
        assert_eq!(failed.notes, sample("v1.2.0"));
        let cached = load(1, || panic!("unexpected retry after restart"));
        assert!(cached.refresh_failed);
        assert_eq!(cached.notes, failed.notes);
    }

    #[test]
    fn unavailable_storage_skips_auto_fetch_but_keeps_manual_result_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let current = Version::new(1, 2, 0);
        let mut unsaved = None;
        let mut load = |force, fetch: fn() -> Result<Vec<ReleaseNote>, ()>| {
            load_history(path, "owner/repo", &current, force, &mut unsaved, fetch)
        };
        assert!(load(false, || panic!("cannot persist attempt")).refresh_failed);
        load(true, || Ok(sample("v2.0.0")));
        for _ in 0..2 {
            assert_eq!(
                load(false, || panic!("unexpected retry")).notes,
                sample("v2.0.0")
            );
        }
    }

    #[test]
    fn first_section_survives_without_version_title() {
        assert_eq!(
            note_lines(
                "### ✨ 核心功能\n介绍\n### 📦 安装说明",
                &Version::new(1, 0, 0)
            ),
            [
                NoteLine::Heading("✨ 核心功能".into()),
                NoteLine::Paragraph("介绍".into()),
            ]
        );
    }

    #[test]
    fn notes_preserve_nested_text_and_stop_before_installation() {
        let body = concat!(
            "## 🚀 MiniTrans_GPUI v1.2.0 更新说明\r\n\r\n正文\r\n",
            "### ✨ 新增功能\r\n- **👀 计数**：`2`\r\n  - #007AFF\r\n",
            "### 📦 安装说明\r\n安装包",
        );
        assert_eq!(
            note_lines(body, &Version::new(1, 2, 0)),
            [
                NoteLine::Paragraph("正文".into()),
                NoteLine::Heading("✨ 新增功能".into()),
                NoteLine::Bullet {
                    text: "👀 计数：2".into(),
                    nested: false
                },
                NoteLine::Bullet {
                    text: "#007AFF".into(),
                    nested: true
                },
            ]
        );
    }
}
