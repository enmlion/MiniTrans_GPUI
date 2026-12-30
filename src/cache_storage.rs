use crate::{dictionary::reject_legacy_cache_path, explanation_cache};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

const CACHE_FILE: &str = "minitrans-cache.sqlite";
const DICTIONARY_FILE: &str = "ecdict.db";
static WRITE_TEST_LOCK: Mutex<()> = Mutex::new(());
static PATHS: Mutex<Option<CachePaths>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheLocationSource {
    Custom,
    Portable,
    SystemFallback,
}

#[derive(Clone, Debug)]
pub struct CachePaths {
    pub root: PathBuf,
    pub dictionary_dir: PathBuf,
    pub tts_dir: PathBuf,
    pub source: CacheLocationSource,
}

impl CachePaths {
    fn new(root: PathBuf, source: CacheLocationSource) -> Self {
        Self {
            dictionary_dir: root.join("dictionary"),
            tts_dir: root.join("tts"),
            root,
            source,
        }
    }
}

fn local_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

pub fn system_paths() -> CachePaths {
    CachePaths::new(
        local_data().join("MiniTrans"),
        CacheLocationSource::SystemFallback,
    )
}

fn preference_file() -> PathBuf {
    system_paths().root.join("gpui-cache-location.json")
}

fn configured_root() -> Option<PathBuf> {
    // A saved null explicitly restores automatic selection, including after a legacy override.
    if let Ok(bytes) = fs::read(preference_file())
        && let Ok(value) = serde_json::from_slice::<Option<PathBuf>>(&bytes)
    {
        return value;
    }
    std::env::var_os("MINITRANS_CACHE_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(crate::settings_store::legacy_cache_directory)
}

pub fn has_custom_root() -> bool {
    configured_root().is_some()
}

fn checked_root(root: PathBuf, source: CacheLocationSource) -> Result<CachePaths, String> {
    let paths = CachePaths::new(root, source);
    for path in [&paths.root, &paths.dictionary_dir, &paths.tts_dir] {
        reject_legacy_cache_path(path)?;
    }
    validate_cache_root(&paths.root)?;
    Ok(paths)
}

fn resolve_cache_paths(custom: Option<&Path>) -> Result<CachePaths, String> {
    if let Some(path) = custom {
        return checked_root(path.to_owned(), CacheLocationSource::Custom);
    }
    if let Ok(executable) = std::env::current_exe()
        && let Some(parent) = executable.parent()
        && let Ok(paths) = checked_root(parent.join("cache"), CacheLocationSource::Portable)
    {
        return Ok(paths);
    }
    let system = system_paths();
    checked_root(system.root, system.source)
}

pub fn paths() -> Result<CachePaths, String> {
    let mut selected = PATHS.lock().map_err(|_| "缓存目录状态不可用。")?;
    if let Some(paths) = selected.as_ref() {
        return Ok(paths.clone());
    }
    let paths =
        resolve_cache_paths(configured_root().as_deref()).or_else(|_| resolve_cache_paths(None))?;
    migrate_legacy_cache_on_first_portable_launch(&paths)?;
    *selected = Some(paths.clone());
    Ok(paths)
}

fn migrate_legacy_cache_on_first_portable_launch(paths: &CachePaths) -> Result<(), String> {
    if paths.source == CacheLocationSource::Portable {
        let mut legacy = system_paths();
        legacy.tts_dir = local_data().join("cache").join("tts");
        migrate_files(&legacy, paths, false)?;
    }
    Ok(())
}

pub fn set_cache_directory(custom: Option<&Path>) -> Result<(), String> {
    let _guard = explanation_cache::CACHE_LOCK
        .lock()
        .map_err(|_| "词典缓存暂不可用。")?;
    let previous = paths()?;
    let next = resolve_cache_paths(custom)?;
    let mut selected = PATHS.lock().map_err(|_| "缓存目录状态不可用。")?;
    migrate_files(&previous, &next, true)?;

    let preference = preference_file();
    reject_legacy_cache_path(&preference)?;
    let parent = preference.parent().ok_or("无法定位缓存设置目录。")?;
    fs::create_dir_all(parent).map_err(|error| format!("无法准备缓存设置目录：{error}"))?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("无法准备缓存目录设置：{error}"))?;
    serde_json::to_writer(&mut staged, &custom)
        .map_err(|error| format!("保存缓存目录设置失败：{error}"))?;
    staged
        .persist(preference)
        .map_err(|error| format!("保存缓存目录设置失败：{error}"))?;
    *selected = Some(next);
    Ok(())
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn migrate_files(old: &CachePaths, new: &CachePaths, merge: bool) -> Result<(), String> {
    if old.tts_dir.is_dir() && !same_path(&old.tts_dir, &new.tts_dir) {
        let source = old
            .tts_dir
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let target_parent = new.root.canonicalize().map_err(|error| error.to_string())?;
        let target = new
            .tts_dir
            .canonicalize()
            .unwrap_or_else(|_| target_parent.join("tts"));
        if target.starts_with(&source) || source.starts_with(&target) {
            return Err("源和目标 TTS 目录不能互相包含。".into());
        }
        copy_directory_atomic(&old.tts_dir, &new.tts_dir)?;
    }
    if same_path(&old.dictionary_dir, &new.dictionary_dir) {
        return Ok(());
    }
    let source = old.dictionary_dir.join(DICTIONARY_FILE);
    let target = new.dictionary_dir.join(DICTIONARY_FILE);
    if source.is_file() && !target.exists() {
        reject_legacy_cache_path(&target)?;
        fs::create_dir_all(&new.dictionary_dir).map_err(|error| error.to_string())?;
        let mut staged = tempfile::NamedTempFile::new_in(&new.dictionary_dir)
            .map_err(|error| format!("准备 ECDICT 迁移失败：{error}"))?;
        let mut input = fs::File::open(source).map_err(|error| error.to_string())?;
        std::io::copy(&mut input, &mut staged)
            .map_err(|error| format!("复制 ECDICT 失败：{error}"))?;
        staged
            .persist_noclobber(target)
            .map_err(|error| format!("迁移 ECDICT 失败：{error}"))?;
    }
    let source = old.dictionary_dir.join(CACHE_FILE);
    let target = new.dictionary_dir.join(CACHE_FILE);
    if source.is_file() && (merge || !target.exists()) && !same_path(&source, &target) {
        merge_ai_database(&source, &target)?;
    }
    Ok(())
}

fn merge_ai_database(source: &Path, destination: &Path) -> Result<(), String> {
    use rusqlite::{Connection, OpenFlags, params};
    // A SQLite read snapshot includes committed WAL records and avoids copying a live WAL.
    reject_legacy_cache_path(source)?;
    let source = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| format!("无法读取原 AI 缓存：{error}"))?;
    let mut rows = source
        .prepare("SELECT cache_key, query, response, created_at FROM ai_explanations")
        .map_err(|error| format!("无法读取原 AI 缓存记录：{error}"))?;
    let mut rows = rows.query([]).map_err(|error| error.to_string())?;
    let mut target = explanation_cache::open_cache_at(destination)?;
    let transaction = target.transaction().map_err(|error| error.to_string())?;
    {
        let mut insert = transaction.prepare(
            "INSERT INTO ai_explanations(cache_key, query, response, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(cache_key) DO UPDATE SET query=excluded.query, response=excluded.response,
             created_at=excluded.created_at WHERE excluded.created_at > ai_explanations.created_at",
        ).map_err(|error| error.to_string())?;
        while let Some(row) = rows.next().map_err(|error| error.to_string())? {
            let key: String = row.get(0).map_err(|error| error.to_string())?;
            let query: String = row.get(1).map_err(|error| error.to_string())?;
            let response: String = row.get(2).map_err(|error| error.to_string())?;
            let created_at: i64 = row.get(3).map_err(|error| error.to_string())?;
            insert
                .execute(params![key, query, response, created_at])
                .map_err(|error| error.to_string())?;
        }
    }
    transaction
        .commit()
        .map_err(|error| format!("提交 AI 缓存迁移失败：{error}"))
}

pub fn validate_cache_root(path: &Path) -> Result<(), String> {
    crate::dictionary::reject_legacy_cache_path(path)?;
    let _guard = WRITE_TEST_LOCK
        .lock()
        .map_err(|_| "缓存目录写入检查暂不可用。".to_string())?;
    fs::create_dir_all(path)
        .map_err(|error| format!("无法创建缓存目录 {}：{error}", path.display()))?;
    let probe = path.join(".write_test");
    let probe = if probe.exists() {
        path.join(format!(".write_test-{}", uuid::Uuid::new_v4().simple()))
    } else {
        probe
    };
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|error| format!("缓存目录不可写 {}：{error}", path.display()))?;
    use std::io::Write;
    if let Err(error) = file.write_all(b"minitrans") {
        drop(file);
        let _ = fs::remove_file(&probe);
        return Err(format!("缓存目录写入测试失败：{error}"));
    }
    drop(file);
    fs::remove_file(&probe).map_err(|error| format!("无法清理缓存目录写入测试文件：{error}"))?;
    Ok(())
}

pub fn copy_directory_atomic(source: &Path, destination: &Path) -> Result<(), String> {
    crate::dictionary::reject_legacy_cache_path(destination)?;
    if source == destination {
        return Ok(());
    }
    if destination.exists() {
        return copy_directory_contents(source, destination)
            .map_err(|error| format!("合并 TTS 缓存失败：{error}"));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| "目标缓存目录无父目录。".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("无法准备缓存目录：{error}"))?;
    let staging = parent.join(format!(".tts-migrating-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir(&staging).map_err(|error| format!("无法创建 TTS 迁移目录：{error}"))?;
    let result = copy_directory_contents(source, &staging)
        .and_then(|_| fs::rename(&staging, destination).map_err(|error| error.to_string()));
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result.map_err(|error| format!("复制 TTS 缓存失败：{error}"))
}

fn copy_directory_contents(source: &Path, destination: &Path) -> Result<(), String> {
    for entry in fs::read_dir(source).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let target = destination.join(entry.file_name());
        crate::dictionary::reject_legacy_cache_path(&target)?;
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            fs::create_dir_all(&target).map_err(|error| error.to_string())?;
            copy_directory_contents(&entry.path(), &target)?;
        } else if kind.is_file() && !target.exists() {
            fs::copy(entry.path(), target).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}
