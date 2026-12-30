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

#[derive(Clone, Deserialize, Serialize)]
struct HistoryCache {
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
pub(crate) fn release_history(retry_missing: bool) -> HistoryLoad {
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
    load_history(&path, repo, &current, retry_missing, &mut unsaved, || {
        fetch_history(repo, &current)
    })
}

fn load_history(
    path: &Path,
    repo: &str,
    current: &Version,
    retry_missing: bool,
    unsaved: &mut Option<HistoryCache>,
    fetch: impl FnOnce() -> Result<Vec<NoteLine>, ()>,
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
            repository: repo.to_owned(),
            attempted_version: String::new(),
            history: HistoryLoad::default(),
        });
    cache.history.notes.retain(|note| {
        note.lines.iter().any(|line| match line {
            NoteLine::Heading(text) | NoteLine::Paragraph(text) | NoteLine::Bullet { text, .. } => {
                !text.trim().is_empty()
            }
        }) && tag_version(&note.version)
            .is_ok_and(|version| version.pre.is_empty() && !version.cmp_precedence(current).is_gt())
    });
    let installed = current.to_string();
    let version = format!("v{current}");
    if cache
        .history
        .notes
        .iter()
        .any(|note| note.version == version)
    {
        cache.history.refresh_failed = false;
        return cache.history;
    }
    if !retry_missing && cache.history.refresh_failed && cache.attempted_version == installed {
        return cache.history;
    }
    cache.attempted_version = installed;
    cache.history.refresh_failed = true;
    // Persist the attempt before going online, even if the process exits mid-request.
    if !retry_missing {
        if !readable || save_history(path, &cache).is_err() {
            return cache.history;
        }
        *unsaved = None;
    }
    if let Ok(lines) = fetch()
        && !lines.is_empty()
    {
        cache
            .history
            .notes
            .insert(0, ReleaseNote { version, lines });
        cache.history.refresh_failed = false;
    } else if !retry_missing || !readable {
        return cache.history;
    }
    *unsaved = save_history(path, &cache).err().map(|_| cache.clone());
    cache.history
}

fn fetch_history(repo: &str, current: &Version) -> Result<Vec<NoteLine>, ()> {
    let client = release_client().map_err(|_| ())?;
    let mut tag = format!("v{current}");
    let get = |tag: &str| request_release(&client, repo, &format!("/tags/{tag}"));
    let response = match get(&tag) {
        Err(error) if error.status() == Some(reqwest::StatusCode::NOT_FOUND) => {
            tag = current.to_string();
            get(&tag)
        }
        result => result,
    };
    let release = response
        .and_then(Response::json::<Release>)
        .map_err(|_| ())?;
    matching_lines(release, &tag, current)
}

fn matching_lines(release: Release, tag: &str, current: &Version) -> Result<Vec<NoteLine>, ()> {
    if release.tag_name != tag || release.draft || release.prerelease {
        return Err(());
    }
    Ok(note_lines(&release.body.ok_or(())?, current))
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
    let mut chars = body
        .split_whitespace()
        .filter(|part| !matches!(*part, "-" | "*" | "+") && !part.chars().all(|c| c == '#'))
        .flat_map(|part| std::iter::once(' ').chain(part.chars()))
        .skip(1);
    let mut summary: String = chars.by_ref().take(96).collect();
    if chars.next().is_some() {
        summary.push('…');
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_exact_published_tag() {
        let current = Version::new(1, 2, 0);
        let release = |tag: &str| Release {
            tag_name: tag.into(),
            body: Some("正文".into()),
            html_url: String::new(),
            draft: false,
            prerelease: false,
        };
        for tag in ["v1.2.0", "1.2.0"] {
            assert!(matching_lines(release(tag), tag, &current).is_ok());
        }
        let tag = "v1.2.0";
        for invalid in [
            release("1.2.0"),
            release("v1.1.0"),
            release("v1.3.0"),
            Release {
                draft: true,
                ..release(tag)
            },
            Release {
                prerelease: true,
                ..release(tag)
            },
        ] {
            assert!(matching_lines(invalid, tag, &current).is_err());
        }
    }

    fn sample(text: &str) -> Vec<NoteLine> {
        vec![NoteLine::Paragraph(text.into())]
    }

    #[test]
    fn matching_notes_skip_fetch_even_for_manual_checks_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        let current = Version::new(1, 2, 0);
        let load = |force, fetch: fn() -> Result<Vec<NoteLine>, ()>| {
            load_history(&path, "owner/repo", &current, force, &mut None, fetch)
        };
        fs::write(&path, b"{").unwrap();
        assert!(!load(false, || Ok(sample("original"))).refresh_failed);
        let cached = load(false, || panic!("unexpected automatic request"));
        assert_eq!(cached.notes[0].lines, sample("original"));
        let manual = load(true, || panic!("already cached"));
        assert_eq!(manual.notes, cached.notes);
        let mut cache: HistoryCache = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        cache.history.notes[0].version = "v1.1.0".into();
        save_history(&path, &cache).unwrap();
        let repaired = load(false, || Ok(sample("installed")));
        assert_eq!(repaired.notes[0].lines, sample("installed"));
        let other = load_history(&path, "other/repo", &current, false, &mut None, || Err(()));
        assert!(other.notes.is_empty());
    }

    #[test]
    fn upgrade_records_failed_attempt_and_keeps_local_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        let load = |minor, force, fetch: fn() -> Result<Vec<NoteLine>, ()>| {
            load_history(
                &path,
                "owner/repo",
                &Version::new(1, minor, 0),
                force,
                &mut None,
                fetch,
            )
        };
        load(1, false, || Ok(sample("old")));
        let failed = load(2, false, || Err(()));
        assert!(failed.refresh_failed);
        assert_eq!(failed.notes[0].version, "v1.1.0");
        let cached = load(2, false, || panic!("unexpected retry after restart"));
        assert!(cached.refresh_failed);
        assert_eq!(cached.notes, failed.notes);
        assert_eq!(load(2, true, || Ok(vec![])).notes, failed.notes);
        assert_eq!(load(2, true, || Err(())).notes, failed.notes);
        let refreshed = load(2, true, || Ok(sample("new")));
        assert_eq!(refreshed.notes[0].version, "v1.2.0");
        assert_eq!(refreshed.notes[1].version, "v1.1.0");
        assert_eq!(
            load(1, false, || panic!("old version already cached")).notes,
            failed.notes
        );
    }

    #[test]
    fn unavailable_storage_skips_auto_fetch_but_keeps_manual_result_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let current = Version::new(1, 2, 0);
        let mut unsaved = None;
        let mut load = |force, fetch: fn() -> Result<Vec<NoteLine>, ()>| {
            load_history(path, "owner/repo", &current, force, &mut unsaved, fetch)
        };
        assert!(load(false, || panic!("cannot persist attempt")).refresh_failed);
        load(true, || Ok(sample("new")));
        for _ in 0..2 {
            assert_eq!(
                load(false, || panic!("unexpected retry")).notes[0].lines,
                sample("new")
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
