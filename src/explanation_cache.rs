use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const CACHE_FILE: &str = "minitrans-cache.sqlite";
const CACHE_NAMESPACE: &[u8] = b"minitrans-dictionary-explanation-v5\0";
const MAX_CACHE_IMPORT_BYTES: u64 = 128 * 1024 * 1024;
pub(crate) static CACHE_LOCK: Mutex<()> = Mutex::new(());

pub fn cache_key(
    mode: &str,
    direction: &str,
    cache_mode: &str,
    model: &str,
    endpoint: &str,
    query: &str,
) -> String {
    let api_mode = match mode {
        "openai-chat" => "OpenaiChat",
        "openai-responses" => "OpenaiResponses",
        "claude" => "Claude",
        "gemini" => "Gemini",
        "youdao" => "Youdao",
        _ => mode,
    };
    let mut digest = Sha256::new();
    digest.update(CACHE_NAMESPACE);
    digest.update(format!(
        "{api_mode}\0{}\0{}\0{}\0{}\0{}",
        direction.trim(),
        cache_mode.trim(),
        model.trim(),
        endpoint,
        query.trim().to_lowercase()
    ));
    format!("{:x}", digest.finalize())
}

/// Reproduces the legacy application's dictionary key, whose direction field
/// was the configured target language instead of the GPUI dictionary direction.
pub fn legacy_dictionary_cache_key(
    mode: &str,
    target_language: &str,
    cache_mode: &str,
    model: &str,
    endpoint: &str,
    query: &str,
) -> String {
    let api_mode = match mode {
        "openai-chat" => "OpenaiChat",
        "openai-responses" => "OpenaiResponses",
        "claude" => "Claude",
        "gemini" => "Gemini",
        "youdao" => "Youdao",
        _ => mode,
    };
    let mut digest = Sha256::new();
    digest.update(CACHE_NAMESPACE);
    digest.update(format!(
        "{api_mode}\0{}\0{}\0{}\0{}\0{}",
        target_language.trim(),
        cache_mode.trim(),
        model.trim(),
        endpoint,
        query.trim().to_lowercase()
    ));
    format!("{:x}", digest.finalize())
}

pub fn sentence_cache_key(
    mode: &str,
    target: &str,
    cache_mode: &str,
    model: &str,
    endpoint: &str,
    prompt: &str,
    query: &str,
) -> String {
    let mut digest = Sha256::new();
    digest.update(prompt.as_bytes());
    digest.update([0]);
    digest.update(query.trim().as_bytes());
    cache_key(
        mode,
        target,
        cache_mode,
        model,
        endpoint,
        &format!("{:x}", digest.finalize()),
    )
}

pub fn cached_explanation(cache_key: &str) -> Result<Option<String>, String> {
    cached_explanation_at(cache_key, &cache_path()?)
}

pub fn cached_dictionary_explanation(
    mode: &str,
    direction: &str,
    target_language: &str,
    model: &str,
    endpoint: &str,
    query: &str,
) -> Result<Option<String>, String> {
    cached_dictionary_explanation_at(
        &cache_path()?,
        mode,
        direction,
        target_language,
        model,
        endpoint,
        query,
    )
}

fn cached_dictionary_explanation_at(
    path: &Path,
    mode: &str,
    direction: &str,
    target_language: &str,
    model: &str,
    endpoint: &str,
    query: &str,
) -> Result<Option<String>, String> {
    let current_key = cache_key(mode, direction, "high", model, endpoint, query);
    if let Some(response) = cached_explanation_at(&current_key, path)? {
        return Ok(Some(response));
    }
    let legacy_key = cache_key(mode, target_language, "high", model, endpoint, query);
    let Some(response) = cached_explanation_at(&legacy_key, path)? else {
        return Ok(None);
    };
    save_explanation_at(&current_key, query, &response, path)?;
    Ok(Some(response))
}

fn cached_explanation_at(cache_key: &str, path: &Path) -> Result<Option<String>, String> {
    let _guard = CACHE_LOCK
        .lock()
        .map_err(|_| "AI 讲解缓存暂不可用。".to_string())?;
    let connection = open_cache_at(path)?;
    connection
        .query_row(
            "SELECT response FROM ai_explanations WHERE cache_key = ?1",
            [cache_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| "读取 AI 讲解缓存失败。".to_string())
}

pub fn save_explanation(cache_key: &str, query: &str, response: &str) -> Result<(), String> {
    save_explanation_at(cache_key, query, response, &cache_path()?)
}

fn save_explanation_at(
    cache_key: &str,
    query: &str,
    response: &str,
    path: &Path,
) -> Result<(), String> {
    let _guard = CACHE_LOCK
        .lock()
        .map_err(|_| "AI 讲解缓存暂不可用。".to_string())?;
    let connection = open_cache_at(path)?;
    connection
        .execute(
            "INSERT INTO ai_explanations(cache_key, query, response)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(cache_key) DO UPDATE SET response=excluded.response, created_at=unixepoch()",
            params![cache_key, query, response],
        )
        .map(|_| ())
        .map_err(|_| "保存 AI 讲解缓存失败。".to_string())
}

pub fn cache_available() -> bool {
    cache_path().is_ok_and(|path| path.is_file())
}

fn open_cache() -> Result<Connection, String> {
    open_cache_at(&cache_path()?)
}

pub(crate) fn open_cache_at(path: &Path) -> Result<Connection, String> {
    crate::dictionary::reject_legacy_cache_path(path)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        crate::dictionary::reject_legacy_cache_path(Path::new(&sidecar))?;
    }
    let parent = path
        .parent()
        .ok_or_else(|| "无法定位 AI 讲解缓存目录。".to_string())?;
    fs::create_dir_all(parent).map_err(|_| "无法创建 AI 讲解缓存目录。".to_string())?;
    let connection = Connection::open(path).map_err(|_| "无法打开 AI 讲解缓存。".to_string())?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|_| "AI 讲解缓存暂不可用。".to_string())?;
    connection
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS ai_explanations (
               cache_key TEXT PRIMARY KEY,
               query TEXT NOT NULL,
               response TEXT NOT NULL,
               created_at INTEGER NOT NULL DEFAULT (unixepoch())
             );",
        )
        .map_err(|_| "无法初始化 AI 讲解缓存。".to_string())?;
    Ok(connection)
}

fn cache_path() -> Result<PathBuf, String> {
    Ok(crate::cache_storage::paths()?
        .dictionary_dir
        .join(CACHE_FILE))
}

pub fn endpoint(settings: &crate::settings_store::ApiSettings) -> Result<String, String> {
    let path = settings.path.trim();
    let host = settings.host.trim().trim_end_matches('/');
    let path = path.trim_start_matches('/');
    reqwest::Url::parse(&format!("{host}/{path}"))
        .map(|url| url.to_string())
        .map_err(|_| "API 主机或路径格式无效。".into())
}

pub fn count_cached_dictionary(
    mode: &str,
    direction: &str,
    target_language: &str,
    model: &str,
    endpoint: &str,
    queries: impl IntoIterator<Item = String>,
) -> Result<usize, String> {
    count_cached_dictionary_at(
        &cache_path()?,
        mode,
        direction,
        target_language,
        model,
        endpoint,
        queries,
    )
}

pub(crate) fn count_cached_dictionary_at(
    path: &Path,
    mode: &str,
    direction: &str,
    target_language: &str,
    model: &str,
    endpoint: &str,
    queries: impl IntoIterator<Item = String>,
) -> Result<usize, String> {
    let _guard = CACHE_LOCK.lock().map_err(|_| "词典缓存暂不可用。")?;
    let cache = open_cache_at(path)?;
    let mut statement = cache
        .prepare(
            "SELECT EXISTS(SELECT 1 FROM ai_explanations WHERE cache_key = ?1)
             OR EXISTS(SELECT 1 FROM ai_explanations WHERE cache_key = ?2)",
        )
        .map_err(|error| format!("准备缓存预览失败：{error}"))?;
    let mut count = 0;
    for query in queries {
        let current_key = cache_key(mode, direction, "high", model, endpoint, &query);
        let legacy_key = cache_key(mode, target_language, "high", model, endpoint, &query);
        count += usize::from(
            statement
                .query_row(params![current_key, legacy_key], |row| {
                    row.get::<_, bool>(0)
                })
                .map_err(|error| format!("读取缓存预览失败：{error}"))?,
        );
    }
    Ok(count)
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AiCacheRecord {
    pub cache_key: String,
    pub query: String,
    pub response: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiCacheStats {
    pub entries: u64,
    pub estimated_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiCacheImportStats {
    pub inserted: u64,
    pub updated: u64,
    pub skipped: u64,
}

pub fn ai_cache_stats() -> Result<AiCacheStats, String> {
    let _guard = CACHE_LOCK.lock().map_err(|_| "词典缓存暂不可用。")?;
    let cache = open_cache()?;
    cache.query_row(
        "SELECT COUNT(*), COALESCE(SUM(length(CAST(cache_key AS BLOB)) + length(CAST(query AS BLOB)) + length(CAST(response AS BLOB)) + 8), 0) FROM ai_explanations",
        [],
        |row| Ok(AiCacheStats { entries: row.get::<_, i64>(0)?.max(0) as u64, estimated_bytes: row.get::<_, i64>(1)?.max(0) as u64 }),
    ).map_err(|error| format!("统计 AI 缓存失败：{error}"))
}

pub fn export_ai_cache() -> Result<Vec<AiCacheRecord>, String> {
    let _guard = CACHE_LOCK.lock().map_err(|_| "词典缓存暂不可用。")?;
    let cache = open_cache()?;
    let mut statement = cache
        .prepare(
            "SELECT cache_key, query, response, created_at FROM ai_explanations ORDER BY cache_key",
        )
        .map_err(|error| format!("准备 AI 缓存导出失败：{error}"))?;
    let mapped = statement
        .query_map([], |row| {
            Ok(AiCacheRecord {
                cache_key: row.get(0)?,
                query: row.get(1)?,
                response: row.get(2)?,
                created_at: row.get(3)?,
            })
        })
        .map_err(|error| format!("读取 AI 缓存导出失败：{error}"))?;
    let records = mapped
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("读取 AI 缓存记录失败：{error}"))?;
    Ok(records)
}

#[allow(dead_code)]
pub fn import_ai_cache(records: &[AiCacheRecord]) -> Result<AiCacheImportStats, String> {
    import_ai_cache_at(records, &cache_path()?)
}

fn import_ai_cache_at(
    records: &[AiCacheRecord],
    path: &Path,
) -> Result<AiCacheImportStats, String> {
    if records.len() > 100_000 {
        return Err("缓存文件超过 100,000 条记录限制。".into());
    }
    for record in records {
        if record.cache_key.trim().is_empty()
            || record.cache_key.len() > 1024
            || !record
                .cache_key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-'))
            || record.query.len() > 256 * 1024
            || record.response.len() > 2 * 1024 * 1024
            || record.created_at < 0
            || record.query.trim().is_empty()
            || record.response.trim().is_empty()
        {
            return Err("缓存文件包含无效或超大记录，未导入任何数据。".into());
        }
    }
    let _guard = CACHE_LOCK.lock().map_err(|_| "词典缓存暂不可用。")?;
    let mut cache = open_cache_at(path)?;
    let transaction = cache
        .transaction()
        .map_err(|error| format!("无法开始缓存导入事务：{error}"))?;
    let mut stats = AiCacheImportStats {
        inserted: 0,
        updated: 0,
        skipped: 0,
    };
    for record in records {
        let existing = transaction
            .query_row(
                "SELECT query, response, created_at FROM ai_explanations WHERE cache_key = ?1",
                [&record.cache_key],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| format!("检查已有缓存记录失败：{error}"))?;
        match existing {
            None => {
                transaction.execute("INSERT INTO ai_explanations(cache_key, query, response, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![record.cache_key, record.query, record.response, record.created_at])
                    .map_err(|error| format!("写入缓存记录失败：{error}"))?;
                stats.inserted += 1;
            }
            Some((query, response, _)) if query == record.query && response == record.response => {
                stats.skipped += 1
            }
            Some((_, _, created_at)) if record.created_at > created_at => {
                transaction.execute("UPDATE ai_explanations SET query = ?2, response = ?3, created_at = ?4 WHERE cache_key = ?1",
                    params![record.cache_key, record.query, record.response, record.created_at])
                    .map_err(|error| format!("更新缓存记录失败：{error}"))?;
                stats.updated += 1;
            }
            Some(_) => stats.skipped += 1,
        }
    }
    transaction
        .commit()
        .map_err(|error| format!("提交缓存导入事务失败：{error}"))?;
    Ok(stats)
}

pub fn clear_ai_cache() -> Result<(), String> {
    let _guard = CACHE_LOCK.lock().map_err(|_| "词典缓存暂不可用。")?;
    let mut cache = open_cache()?;
    let transaction = cache
        .transaction()
        .map_err(|error| format!("无法开始清空缓存事务：{error}"))?;
    transaction
        .execute("DELETE FROM ai_explanations", [])
        .map_err(|error| format!("清空 AI 缓存失败：{error}"))?;
    transaction
        .commit()
        .map_err(|error| format!("提交清空缓存事务失败：{error}"))
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WordCacheExport {
    version: u32,
    exported_at: String,
    #[serde(rename = "type")]
    export_type: String,
    items: Vec<AiCacheRecord>,
}

pub fn export_word_cache(output: &Path) -> Result<usize, String> {
    if !output
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return Err("缓存导出文件必须使用 .json 扩展名。".into());
    }
    let items = export_ai_cache()?;
    let export = WordCacheExport {
        version: 1,
        exported_at: iso_utc_timestamp(),
        export_type: "minitrans_word_cache".into(),
        items,
    };
    let count = export.items.len();
    crate::dictionary::reject_legacy_cache_path(output)?;
    let parent = output.parent().ok_or("无法定位导出目录。")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("准备缓存导出文件失败：{error}"))?;
    {
        let mut output = BufWriter::new(file.as_file_mut());
        serde_json::to_writer_pretty(&mut output, &export)
            .map_err(|error| format!("写入缓存导出 JSON 失败：{error}"))?;
        output
            .flush()
            .map_err(|error| format!("写入缓存导出文件失败：{error}"))?;
    }
    file.persist(output)
        .map_err(|error| format!("保存缓存导出文件失败：{error}"))?;
    Ok(count)
}

#[allow(dead_code)]
pub fn import_word_cache(input: &Path) -> Result<AiCacheImportStats, String> {
    import_word_cache_with_profile(input, None)
}

pub fn import_word_cache_with_profile(
    input: &Path,
    legacy_profile: Option<(&str, &str, &str)>,
) -> Result<AiCacheImportStats, String> {
    import_word_cache_to_cache(input, legacy_profile, &cache_path()?)
}

fn import_word_cache_to_cache(
    input: &Path,
    legacy_profile: Option<(&str, &str, &str)>,
    cache_db_path: &Path,
) -> Result<AiCacheImportStats, String> {
    if !input
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return Err("缓存导入文件必须使用 .json 扩展名。".into());
    }
    let file = fs::File::open(input).map_err(|error| format!("读取缓存文件失败：{error}"))?;
    let size = file
        .metadata()
        .map_err(|error| format!("读取缓存文件信息失败：{error}"))?
        .len();
    if size > MAX_CACHE_IMPORT_BYTES {
        return Err("缓存 JSON 超过 128 MB 限制。".into());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_CACHE_IMPORT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("读取缓存文件失败：{error}"))?;
    if bytes.len() as u64 > MAX_CACHE_IMPORT_BYTES {
        return Err("缓存 JSON 超过 128 MB 限制。".into());
    }
    let export: WordCacheExport =
        serde_json::from_slice(&bytes).map_err(|error| format!("缓存 JSON 格式无效：{error}"))?;
    if export.version != 1 || export.export_type != "minitrans_word_cache" {
        return Err("缓存文件类型或版本不受支持，未修改现有缓存。".into());
    }
    let Some((mode, direction, target_language)) = legacy_profile else {
        return import_ai_cache_at(&export.items, cache_db_path);
    };
    let mut items = export.items;
    if let Ok(Some(settings)) = crate::settings_store::load(Some(mode))
        && let Ok(endpoint) = endpoint(&settings)
    {
        for item in &mut items {
            let legacy_key = legacy_dictionary_cache_key(
                mode,
                target_language,
                "high",
                &settings.model,
                &endpoint,
                &item.query,
            );
            if item.cache_key == legacy_key {
                item.cache_key = cache_key(
                    mode,
                    direction,
                    "high",
                    &settings.model,
                    &endpoint,
                    &item.query,
                );
            }
        }
    }
    import_ai_cache_at(&items, cache_db_path)
}

fn iso_utc_timestamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        day_seconds / 3_600,
        day_seconds / 60 % 60,
        day_seconds % 60
    )
}

#[cfg(test)]
mod compatibility_tests {
    use super::*;

    #[test]
    fn imports_legacy_json_and_hits_normalized_word_without_network_fallback() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("legacy-cache.json");
        let database = directory.path().join("dictionary-cache.sqlite");
        let mode = "openai-chat";
        let target_language = "中文（简体）";
        let model = "test-model";
        let endpoint = "https://example.invalid/v1";
        let legacy_key = legacy_dictionary_cache_key(
            mode,
            target_language,
            "high",
            model,
            endpoint,
            "  abandon  ",
        );
        let json = serde_json::json!({
            "version": 1,
            "exported_at": "2025-01-01T00:00:00Z",
            "type": "minitrans_word_cache",
            "items": [{
                "cache_key": legacy_key,
                "query": "abandon",
                "response": "完整的历史讲解文本",
                "created_at": 1735689600
            }]
        });
        fs::write(&input, serde_json::to_vec(&json).unwrap()).unwrap();

        let imported = import_word_cache_to_cache(&input, None, &database).unwrap();
        assert_eq!(imported.inserted, 1);

        let mut network_called = false;
        let cached = cached_dictionary_explanation_at(
            &database,
            mode,
            "英汉互译",
            target_language,
            model,
            endpoint,
            "  ABANDON  ",
        )
        .unwrap();
        if cached.is_none() {
            network_called = true;
        }
        assert_eq!(cached.as_deref(), Some("完整的历史讲解文本"));
        assert!(!network_called);
        let unified_key = cache_key(mode, "英汉互译", "high", model, endpoint, "abandon");
        assert_eq!(
            cached_explanation_at(&unified_key, &database)
                .unwrap()
                .as_deref(),
            Some("完整的历史讲解文本")
        );

        let batch_cached = count_cached_dictionary_at(
            &database,
            mode,
            "英汉互译",
            target_language,
            model,
            endpoint,
            ["  ABANDON  ".to_string(), "ability".to_string()],
        )
        .unwrap();
        assert_eq!(batch_cached, 1);
        assert_eq!(2_usize.saturating_sub(batch_cached), 1);
    }
}
