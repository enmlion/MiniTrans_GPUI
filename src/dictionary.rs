use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct WordEntry {
    pub word: String,
    pub phonetic: String,
    pub pos: String,
    pub translation: String,
    pub exchange: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadwordDefinition {
    pub pos: String,
    pub meaning: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChineseHeadwordLookup {
    pub word: String,
    pub short_def: String,
    pub uk_phonetic: String,
    pub us_phonetic: String,
    pub definitions: Vec<HeadwordDefinition>,
    pub word_forms: Vec<String>,
}

#[derive(serde::Deserialize)]
struct ChineseHeadwordLookupResponse {
    word: String,
    #[serde(rename = "shortDef", alias = "short_def")]
    short_def: String,
    #[serde(default)]
    uk_phonetic: String,
    #[serde(default)]
    us_phonetic: String,
    #[serde(default)]
    definitions: Vec<HeadwordDefinitionResponse>,
    #[serde(default)]
    word_forms: Vec<String>,
}

#[derive(serde::Deserialize)]
struct HeadwordDefinitionResponse {
    pos: String,
    meaning: String,
}

pub fn chinese_headword_lookup_prompt() -> &'static str {
    "根据用户输入的中文单词或短语，给出最常用、最自然的英文词头对应项，用于英汉词典反查。只返回一个 JSON 对象，不要 Markdown 代码围栏或其他文字，结构必须为 {\"word\":\"英文词头\",\"shortDef\":\"中文对应释义\",\"uk_phonetic\":\"英式音标\",\"us_phonetic\":\"美式音标\",\"definitions\":[{\"pos\":\"v.\",\"meaning\":\"中文基础释义\"}],\"word_forms\":[\"现在分词 running\"]}。word 必须是英文词或短语，音标不加斜线，definitions 按实际词性列出，不确定字段用空字符串或空数组，不要编造。"
}

pub fn parse_chinese_headword_lookup(response: &str) -> Result<ChineseHeadwordLookup, String> {
    let start = response
        .find('{')
        .ok_or_else(|| "中文词典反查没有返回 JSON。".to_string())?;
    let end = response
        .rfind('}')
        .filter(|end| *end >= start)
        .ok_or_else(|| "中文词典反查 JSON 不完整。".to_string())?;
    let parsed: ChineseHeadwordLookupResponse = serde_json::from_str(&response[start..=end])
        .map_err(|_| "中文词典反查 JSON 格式无效。".to_string())?;
    let word = parsed.word.trim().to_string();
    if word.is_empty()
        || !word
            .bytes()
            .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'-' | b'\'' | b' '))
    {
        return Err("中文词典反查没有返回有效英文词头。".to_string());
    }
    Ok(ChineseHeadwordLookup {
        word,
        short_def: parsed.short_def.trim().to_string(),
        uk_phonetic: parsed.uk_phonetic.trim().to_string(),
        us_phonetic: parsed.us_phonetic.trim().to_string(),
        definitions: parsed
            .definitions
            .into_iter()
            .filter_map(|definition| {
                let pos = definition.pos.trim();
                let meaning = definition.meaning.trim();
                (!pos.is_empty() && !meaning.is_empty()).then(|| HeadwordDefinition {
                    pos: pos.to_string(),
                    meaning: meaning.to_string(),
                })
            })
            .collect(),
        word_forms: parsed
            .word_forms
            .into_iter()
            .map(|form| form.trim().to_string())
            .filter(|form| !form.is_empty())
            .collect(),
    })
}

pub struct Dictionary {
    connection: Connection,
    path: PathBuf,
}
pub fn explanation_prompt(chinese_source: bool) -> String {
    explanation_prompt_for_headword(chinese_source, None)
}

pub fn explanation_prompt_for_headword(
    chinese_source: bool,
    english_headword: Option<&str>,
) -> String {
    let resolved_headword = english_headword.filter(|word| !word.trim().is_empty());
    let subject = if chinese_source {
        let resolved = resolved_headword
            .map(|word| format!("词头反查得到的目标英文表达是“{}”。", word.trim()))
            .unwrap_or_default();
        format!(
            "输入是中文单词或短语。{resolved}先点明最自然的英文对应词，再围绕该英文表达讲解，不要把中文原词当成讲解目标。"
        )
    } else {
        "围绕用户输入的英文词条或短语讲解。".to_string()
    };
    let core_highlight_rule = match (chinese_source, resolved_headword) {
        (true, Some(word)) => format!(
            "本节第一句必须以英文目标表达“{}”开头。**必须且仅使用一组** `==...==` 包裹该英文目标表达（可包含词头的简短常用表达），不得高亮中文原词或中文释义。",
            word.trim()
        ),
        _ => "**必须且仅使用一组** `==...==`，只包裹最凝练的核心中文义项短语。".to_string(),
    };
    format!(
        "你是讲解准确、清楚有重点的英语词典老师。{subject}直接用中文 Markdown 回答，不写开场白、总结或客套话，不输出 JSON、内部标记、年级或考试名称。全文控制在 280～450 个汉字左右，优先保留最有用的信息，不重复解释，不编造词义或搭配。严格按以下四部分组织：\n\n### 核心画面 / 一句话释义\n用 1～2 句话讲清核心意思和具体画面感。若有多个常见义项，只用一两句说明它们之间最自然的联系，不展开罕见义项。{core_highlight_rule} 高亮内容不得含引导词（如“可指”“常指”“是指”“核心是”“核心义为”“核心义项是”“指的是”“泛指”“多指”）、括号中的补充说明或例举、首尾标点、逗号/分号连接的其他分句；不要包裹整句。其他小节不得使用 `==...==`。\n\n### 考试解析\n最多列 2～3 条，每条只用一句话指出该词最值得注意的词形或词性转换、固定搭配或介词、形近易混词、阅读中的熟词生义。只列真实相关且有辨识价值的考点，没有就跳过，不写空话。\n\n### 常见用法与搭配\n只给 3 个最核心的搭配或句型，不另列独立例句清单。每条按“英文搭配（中文意思；极简侧重或避坑提示）—短英文例句（中文翻译）”书写。例句自然、准确、简短。\n\n### 近义词与词性辨析\n本节可省略。确有必要时选 1～2 个最容易混淆的词，用 2～3 句话说明各自适合的语境和侧重点；顺带提及最多 1～2 个常用衍生词性及典型搭配。没有贴切内容时省略，不要凑数。\n\n在「考试解析」「常见用法与搭配」「近义词与词性辨析」中，对关键英文单词、词形及搭配适度使用 Markdown `**...**` 加粗，不得在这些小节使用 `==...==`，也不要过度加粗。"
    )
}

#[cfg(test)]
mod chinese_headword_tests {
    use super::{explanation_prompt_for_headword, parse_chinese_headword_lookup};

    #[test]
    fn parses_legacy_style_chinese_headword_lookup_json() {
        let parsed = parse_chinese_headword_lookup(
            r#"{"word":"running","shortDef":"跑步","uk_phonetic":"ˈrʌnɪŋ","us_phonetic":"ˈrʌnɪŋ","definitions":[{"pos":"n.","meaning":"跑步；赛跑运动"},{"pos":"v.","meaning":"run 的现在分词"}],"word_forms":["现在分词 running"]}"#,
        )
        .expect("valid headword lookup JSON");

        assert_eq!(parsed.word, "running");
        assert_eq!(parsed.short_def, "跑步");
        assert_eq!(parsed.definitions.len(), 2);
        assert_eq!(parsed.word_forms, ["现在分词 running"]);
    }

    #[test]
    fn chinese_explanation_prompt_targets_resolved_english_headword() {
        let prompt = explanation_prompt_for_headword(true, Some("running"));

        assert!(prompt.contains("第一句必须以英文目标表达“running”开头"));
        assert!(prompt.contains("包裹该英文目标表达"));
        assert!(prompt.contains("不得高亮中文原词"));
        assert!(!prompt.contains("只包裹最凝练的核心中文义项短语"));
    }
}

pub fn open_default() -> Result<Dictionary, String> {
    let mut paths = vec![default_database_path()];
    if let Ok(executable) = std::env::current_exe() {
        if let Some(parent) = executable.parent() {
            paths.push(parent.join("cache").join("dictionary").join("ecdict.db"));
        }
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        paths.push(PathBuf::from(local_app_data).join("MiniTrans/dictionary/ecdict.db"));
    }
    paths.push(PathBuf::from(
        r"D:\MiniTrans\src-tauri\target\release\cache\dictionary\ecdict.db",
    ));

    let mut probed = Vec::new();
    let mut invalid = None;
    for database_path in deduplicate(paths) {
        probed.push(database_path.display().to_string());
        if !database_path.is_file() {
            continue;
        }
        match open_at(&database_path) {
            Ok(dictionary) => return Ok(dictionary),
            Err(error) => {
                invalid.get_or_insert_with(|| {
                    format!("无法只读打开 ECDICT {}：{error}", database_path.display())
                });
            }
        }
    }

    Err(invalid
        .unwrap_or_else(|| format!("未找到本地 ECDICT 词库。已探测路径：{}", probed.join("；"))))
}

pub fn open_at(path: &Path) -> Result<Dictionary, String> {
    let connection = open_database(path)?;
    Ok(Dictionary {
        connection,
        path: path.to_path_buf(),
    })
}

pub fn default_database_path() -> PathBuf {
    if let Some(path) = std::env::var_os("MINITRANS_DICTIONARY_DIR").filter(|path| !path.is_empty())
    {
        let path = PathBuf::from(path);
        return if path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("ecdict.db"))
        {
            path
        } else {
            path.join("ecdict.db")
        };
    }
    crate::cache_storage::paths()
        .map(|paths| paths.dictionary_dir)
        .unwrap_or_else(|_| crate::cache_storage::system_paths().dictionary_dir)
        .join("ecdict.db")
}

pub fn tts_cache_dir() -> PathBuf {
    crate::cache_storage::paths()
        .map(|paths| paths.tts_dir)
        .unwrap_or_else(|_| crate::cache_storage::system_paths().tts_dir)
}

pub fn validate_and_install(
    source: &Path,
    check_cancelled: impl Fn() -> Result<(), String>,
    before_install: impl FnOnce(),
) -> Result<PathBuf, String> {
    check_cancelled()?;
    if !source.is_file() {
        return Err("找不到指定的数据库文件。".into());
    }
    if !source
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("db") || extension.eq_ignore_ascii_case("sqlite")
        })
    {
        return Err("请选择 .db 或 .sqlite 格式的 ECDICT 数据库。".into());
    }
    let destination = default_database_path();
    reject_legacy_cache_path(&destination)?;
    let root = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(root).map_err(|error| format!("无法创建词库目录：{error}"))?;
    reject_legacy_cache_path(&destination)?;
    let mut staged = tempfile::Builder::new()
        .prefix(".ecdict-import-")
        .tempfile_in(root)
        .map_err(|error| format!("无法创建词库导入临时文件：{error}"))?;
    let mut input =
        fs::File::open(source).map_err(|error| format!("无法读取待导入词库：{error}"))?;
    let mut buffer = vec![0_u8; 128 * 1024];
    loop {
        check_cancelled()?;
        let bytes = input
            .read(&mut buffer)
            .map_err(|error| format!("读取待导入词库失败：{error}"))?;
        if bytes == 0 {
            break;
        }
        staged
            .write_all(&buffer[..bytes])
            .map_err(|error| format!("复制词库失败：{error}"))?;
    }
    drop(input);
    staged
        .as_file()
        .sync_all()
        .map_err(|error| format!("同步待导入词库失败：{error}"))?;
    check_cancelled()?;
    let validation = open_database(staged.path())?;
    drop(validation);
    before_install();
    check_cancelled()?;
    staged
        .persist(&destination)
        .map_err(|error| format!("原子替换词库失败：{}", error.error))?;
    Ok(destination)
}

pub(crate) fn reject_legacy_cache_path(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let legacy = Path::new(r"D:\MiniTrans");
        let resolved_legacy = legacy
            .canonicalize()
            .unwrap_or_else(|_| legacy.to_path_buf());
        let absolute =
            std::path::absolute(path).map_err(|error| format!("无法解析本机数据路径：{error}"))?;
        let in_legacy = |path: &Path| {
            let path = path.to_string_lossy().to_ascii_lowercase();
            let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
            let legacy = resolved_legacy.to_string_lossy().to_ascii_lowercase();
            let legacy = legacy.strip_prefix(r"\\?\").unwrap_or(&legacy);
            path == legacy
                || path
                    .strip_prefix(legacy)
                    .is_some_and(|suffix| suffix.starts_with(['\\', '/']))
        };
        if in_legacy(&absolute)
            || absolute
                .ancestors()
                .find_map(|ancestor| ancestor.canonicalize().ok())
                .is_some_and(|resolved| in_legacy(&resolved))
        {
            return Err("老项目目录只读，请将缓存或词库目标目录设置到其他位置。".into());
        }
    }
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

impl Dictionary {
    pub fn preset_words(&self, preset: &str) -> Result<Vec<String>, String> {
        let ecdict = &self.connection;
        let preset = preset.trim().to_ascii_lowercase();
        let (sql, parameter): (&str, Option<String>) = match preset.as_str() {
            "gk" | "cet4" | "cet6" => (
                "SELECT word FROM stardict WHERE lower(COALESCE(tag, '')) LIKE ?1 ORDER BY word COLLATE NOCASE",
                Some(format!("%{preset}%")),
            ),
            "common" => {
                let has_frq: bool = ecdict
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('stardict') WHERE name = 'frq')",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(|error| format!("检查 ECDICT frq 字段失败：{error}"))?;
                let has_oxford: bool = ecdict
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('stardict') WHERE name = 'oxford')",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(|error| format!("检查 ECDICT oxford 字段失败：{error}"))?;
                if has_frq {
                    (
                        "SELECT word FROM stardict WHERE CAST(COALESCE(frq, 0) AS INTEGER) > 0 ORDER BY CAST(frq AS INTEGER) ASC, word COLLATE NOCASE LIMIT 10000",
                        None,
                    )
                } else if has_oxford {
                    (
                        "SELECT word FROM stardict WHERE CAST(COALESCE(oxford, 0) AS INTEGER) = 1 ORDER BY word COLLATE NOCASE LIMIT 10000",
                        None,
                    )
                } else {
                    return Err(
                        "当前 ECDICT 不包含 frq 或 oxford 字段，无法提取日常常用词。".into(),
                    );
                }
            }
            _ => return Err("不支持的 ECDICT 词表预设。".into()),
        };
        let mut statement = ecdict
            .prepare(sql)
            .map_err(|error| format!("准备 ECDICT 词表查询失败：{error}"))?;
        let rows = match parameter {
            Some(parameter) => statement
                .query_map([parameter], |row| row.get::<_, String>(0))
                .map_err(|error| format!("读取 ECDICT 词表失败：{error}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| format!("读取 ECDICT 词条失败：{error}"))?,
            None => statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|error| format!("读取 ECDICT 常用词失败：{error}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| format!("读取 ECDICT 常用词条失败：{error}"))?,
        };
        let limit = if preset == "common" { 2500 } else { usize::MAX };
        Ok(rows
            .into_iter()
            .map(|word| word.trim().to_string())
            .filter(|word| {
                !word.is_empty()
                    && word
                        .bytes()
                        .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'-' | b'\''))
            })
            .take(limit)
            .collect())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn lookup(&self, query: &str) -> Result<Option<WordEntry>, String> {
        let word = query.trim().to_ascii_lowercase();
        if word.is_empty()
            || word.len() > 64
            || !word.bytes().all(|byte| {
                byte.is_ascii_alphabetic()
                    || byte.is_ascii_whitespace()
                    || matches!(byte, b'-' | b'\'')
            })
        {
            return Ok(None);
        }

        self.connection
            .query_row(
                "SELECT word, phonetic, pos, translation, exchange, tag
                 FROM stardict WHERE word = ?1 COLLATE NOCASE LIMIT 1",
                params![word],
                |row| {
                    let entry = WordEntry {
                        word: row.get(0)?,
                        phonetic: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        pos: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        translation: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                        exchange: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    };
                    // Preserve lookup errors for invalid ECDICT tag values.
                    let _ = row.get::<_, Option<String>>(5)?;
                    Ok(entry)
                },
            )
            .optional()
            .map_err(|error| format!("本地词库查询失败：{error}"))
    }

    pub fn random_words(&self, excluded: &[String], count: usize) -> Vec<String> {
        if count == 0 {
            return Vec::new();
        }
        let excluded = excluded
            .iter()
            .map(|word| word.trim().to_ascii_lowercase())
            .collect::<HashSet<_>>();
        let columns = match self.connection.prepare("PRAGMA table_info(stardict)") {
            Ok(mut statement) => match statement.query_map([], |row| row.get::<_, String>(1)) {
                Ok(rows) => rows.filter_map(Result::ok).collect::<HashSet<_>>(),
                Err(_) => return Vec::new(),
            },
            Err(_) => return Vec::new(),
        };
        let mut common_conditions = Vec::new();
        if columns.contains("oxford") {
            common_conditions.push("COALESCE(oxford, 0) = 1".to_string());
        }
        if columns.contains("frq") {
            common_conditions.push("COALESCE(frq, 0) BETWEEN 1 AND 8000".to_string());
        }
        if columns.contains("tag") {
            common_conditions.push(
                "(',' || replace(replace(replace(lower(COALESCE(tag, '')), ' ', ','), '/', ','), ';', ',') || ',') LIKE '%,zk,%'
                 OR (',' || replace(replace(replace(lower(COALESCE(tag, '')), ' ', ','), '/', ','), ';', ',') || ',') LIKE '%,gk,%'
                 OR (',' || replace(replace(replace(lower(COALESCE(tag, '')), ' ', ','), '/', ','), ';', ',') || ',') LIKE '%,cet4,%'
                 OR (',' || replace(replace(replace(lower(COALESCE(tag, '')), ' ', ','), '/', ','), ';', ',') || ',') LIKE '%,cet6,%'"
                    .to_string(),
            );
        }
        let common_filter = if common_conditions.is_empty() {
            "1 = 1".to_string()
        } else {
            format!("({})", common_conditions.join(" OR "))
        };
        let mut statement = match self.connection.prepare(&format!(
            "SELECT word, translation FROM stardict
             WHERE rowid >= ?1
               AND length(word) BETWEEN 2 AND 24
               AND word = lower(word)
               AND translation IS NOT NULL AND trim(translation) != ''
               AND {common_filter}
             ORDER BY rowid LIMIT 1"
        )) {
            Ok(statement) => statement,
            Err(_) => return Vec::new(),
        };
        let max_rowid = self
            .connection
            .query_row("SELECT COALESCE(MAX(rowid), 1) FROM stardict", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(1)
            .max(1);

        let mut selected = Vec::with_capacity(count);
        for _ in 0..count.saturating_mul(64).max(64) {
            let start_rowid = self
                .connection
                .query_row("SELECT abs(random() % ?1)", [max_rowid], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap_or(0);
            let candidate = match statement
                .query_row([start_rowid], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .optional()
            {
                Ok(Some(candidate)) => candidate,
                Ok(None) => match statement
                    .query_row([0i64], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .optional()
                {
                    Ok(Some(candidate)) => candidate,
                    Ok(None) | Err(_) => break,
                },
                Err(_) => break,
            };
            let (word, translation) = candidate;
            let word = word.trim();
            if !word.is_empty()
                && word.chars().next().is_some_and(char::is_lowercase)
                && word
                    .bytes()
                    .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'-' | b'\''))
                && translation.chars().any(is_chinese_character)
                && !excluded.contains(&word.to_ascii_lowercase())
                && !selected
                    .iter()
                    .any(|selected: &String| selected.eq_ignore_ascii_case(word))
            {
                selected.push(word.to_string());
                if selected.len() == count {
                    break;
                }
            }
        }
        selected
    }
}

pub fn format_exchange_items(raw: &str) -> Vec<String> {
    let labels = [
        ("p", "过去式"),
        ("d", "过去分词"),
        ("i", "现在分词"),
        ("3", "第三人称单数"),
        ("s", "名词复数"),
        ("r", "比较级"),
        ("t", "最高级"),
    ];
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for (code, label) in labels {
        for item in raw.split('/') {
            let Some((kind, form)) = item.split_once(':') else {
                continue;
            };
            let form = form.trim();
            if kind.trim() == code && !form.is_empty() && seen.insert(form.to_ascii_lowercase()) {
                entries.push(format!("{label} {form}"));
            }
        }
    }
    entries
}

pub fn format_definitions(pos_metadata: &str, translation: &str) -> Vec<(String, String)> {
    fn normalized_pos(value: &str) -> Option<&'static str> {
        match value.trim_end_matches('.').to_ascii_lowercase().as_str() {
            "v" | "vt" | "vi" => Some("动词"),
            "n" => Some("名词"),
            "adj" | "a" | "j" => Some("形容词"),
            "adv" | "ad" | "r" => Some("副词"),
            "prep" => Some("介词"),
            "conj" => Some("连词"),
            "pron" => Some("代词"),
            "int" | "interj" => Some("感叹词"),
            "aux" => Some("助动词"),
            "art" => Some("冠词"),
            "num" => Some("数词"),
            _ => None,
        }
    }

    let order = [
        "动词",
        "名词",
        "形容词",
        "副词",
        "介词",
        "连词",
        "代词",
        "感叹词",
        "助动词",
        "冠词",
        "数词",
    ];
    let mut weights = std::collections::HashMap::new();
    for item in pos_metadata.split('/') {
        let Some((raw_pos, raw_weight)) = item.split_once(':') else {
            continue;
        };
        let Ok(weight) = raw_weight.parse::<u8>() else {
            continue;
        };
        if let Some(normalized) = normalized_pos(raw_pos) {
            weights
                .entry(normalized)
                .and_modify(|existing: &mut u8| *existing = (*existing).max(weight))
                .or_insert(weight);
        }
    }

    let mut grouped: std::collections::HashMap<&'static str, Vec<String>> =
        std::collections::HashMap::new();
    for line in translation
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let Some((label, meaning)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let Some(pos) = normalized_pos(label) else {
            continue;
        };
        let meanings = grouped.entry(pos).or_default();
        for item in meaning.split([',', '，', ';', '；', '/', '、']) {
            let item = item.trim().trim_matches(['。', ' ']);
            if !item.is_empty() && !meanings.iter().any(|existing| existing == item) {
                meanings.push(item.to_string());
            }
        }
    }

    let mut positions = grouped
        .iter()
        .filter_map(|(pos, meanings)| {
            let weight = weights.get(pos).copied()?;
            (!meanings.is_empty()).then(|| {
                (
                    *pos,
                    weight,
                    order
                        .iter()
                        .position(|candidate| candidate == pos)
                        .unwrap_or(usize::MAX),
                )
            })
        })
        .collect::<Vec<_>>();
    positions.sort_by_key(|(_, weight, rank)| (std::cmp::Reverse(*weight), *rank));
    positions
        .into_iter()
        .take(3)
        .map(|(pos, _, _)| {
            let mut meanings = grouped.remove(pos).unwrap_or_default();
            meanings.truncate(5);
            (pos.to_string(), meanings.join("，"))
        })
        .collect()
}

fn is_chinese_character(character: char) -> bool {
    matches!(character as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

fn open_database(path: &Path) -> Result<Connection, String> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = if reject_legacy_cache_path(path).is_err() {
        // SQLite can create WAL sidecars even for read-only connections.
        let absolute = path.canonicalize().map_err(|error| error.to_string())?;
        let mut uri =
            reqwest::Url::from_file_path(absolute).map_err(|_| "无法编码老版词库的只读路径。")?;
        uri.set_query(Some("immutable=1"));
        Connection::open_with_flags(uri.as_str(), flags | OpenFlags::SQLITE_OPEN_URI)
    } else {
        Connection::open_with_flags(path, flags)
    }
    .map_err(|error| error.to_string())?;
    connection
        .busy_timeout(std::time::Duration::from_millis(500))
        .map_err(|error| error.to_string())?;
    let has_table: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='stardict')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if !has_table {
        return Err("数据库中没有 ECDICT 所需的 stardict 表。".into());
    }
    for column in ["word", "phonetic", "translation", "pos", "exchange", "tag"] {
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('stardict') WHERE name = ?1)",
                [column],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !exists {
            return Err(format!("ECDICT stardict 表缺少 {column} 字段。"));
        }
    }
    Ok(connection)
}

fn deduplicate(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.to_string_lossy().to_ascii_lowercase()))
        .collect()
}
