use serde_json::{Map, Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

const DEFAULT_MODE: &str = "openai-chat";
pub const DEFAULT_SYSTEM_PROMPT: &str = "你是一名专业翻译与词典助手。请自动识别输入内容的语言和类型，按以下规则用 {target_lang} 输出：\n\n【如果输入是单个单词（或极简短语）】\n请按以下结构给出精简词典解析（不要有多余寒暄）：\n先用一句话概括最常见的意思和词性，然后换行列出：\n- **词性**：...\n- **音标**：英 /.../，美 /.../（仅英文单词提供）\n- **常见搭配**：\n  - 搭配1（中文释义）\n  - 搭配2（中文释义）\n  - 搭配3（中文释义）\n- **例句**：英文例句。（中文翻译）\n\n【如果输入是句子或段落】\n请将其准确翻译为自然地道、符合母语者表达习惯的 {target_lang}。不要生硬、不要带有机翻感，保留原文格式、换行及专业术语，仅输出译文，其余任何解释或多余内容一概不输出。";
static SAVE_LOCK: Mutex<()> = Mutex::new(());
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct ApiSettings {
    pub mode: String,
    pub host: String,
    pub path: String,
    pub model: String,
    pub reasoning_enabled: bool,
    pub models: Vec<String>,
}

pub enum KeyChange {
    Keep,
    Set(String),
    Clear,
}

#[derive(Clone, Debug)]
pub struct GeneralPreferences {
    pub selection_toolbar: bool,
    pub target_language: String,
    pub dictionary_ai_mode: String,
    pub reading_engine: String,
    pub tts_base_url: String,
    pub tts_model: String,
    pub tts_voice_us: String,
    pub tts_voice_uk: String,
    pub tts_accent: String,
    pub tts_rate: f32,
    pub tts_auto_pronounce: bool,
    pub tts_hover_pronounce: bool,
}

#[derive(Clone, Debug)]
pub struct LoadedGeneralPreferences {
    pub preferences: GeneralPreferences,
    pub tts_api_key_configured: bool,
}

pub enum TtsKeyChange {
    Keep,
    Set(String),
    Clear,
}

pub const MOTION_OPTIONS: [(&str, &str); 4] = [
    ("off", "关闭"),
    ("low", "弱"),
    ("medium", "标准"),
    ("high", "强"),
];

pub const FONT_FAMILY_OPTIONS: [(&str, &str); 6] = [
    ("harmony", "鸿蒙字体"),
    ("system", "系统默认"),
    ("yahei", "微软雅黑"),
    ("pingfang", "苹方 / 思源黑体"),
    ("serif", "衬线体"),
    ("mono", "等宽字体"),
];

pub const FONT_SIZE_OPTIONS: [(u16, &str); 5] = [
    (14, "14px"),
    (15, "15px"),
    (16, "16px"),
    (18, "18px"),
    (20, "20px"),
];

pub const TEXT_REVEAL_OPTIONS: [(&str, &str); 5] = [
    ("blur", "墨水对焦"),
    ("scramble", "乱码解码"),
    ("wipe", "光斑揭开"),
    ("slide", "字幕上推"),
    ("pop", "气泡微弹"),
];

pub const LOADING_OPTIONS: [(&str, &str); 4] = [
    ("decode", "字符解码"),
    ("glide", "跨语滑翔"),
    ("shimmer", "扫光骨架"),
    ("dots", "灵动气泡"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppearancePreferences {
    pub motion_level: usize,
    pub font_family: usize,
    pub font_size: usize,
    pub text_reveal_style: usize,
    pub loading_style: usize,
}

impl Default for AppearancePreferences {
    fn default() -> Self {
        Self {
            motion_level: 2,
            font_family: 0,
            font_size: 2,
            text_reveal_style: 0,
            loading_style: 0,
        }
    }
}

pub fn load_appearance_preferences() -> Result<AppearancePreferences, String> {
    let path = config_path()?;
    let defaults = AppearancePreferences::default();
    let Some((_, document)) = read_document(&path)? else {
        return Ok(defaults);
    };
    let root = document.as_object().ok_or("设置文件的根节点必须是对象。")?;
    let text_option = |key: &str, options: &[(&str, &str)], default: usize| {
        root.get(key)
            .and_then(Value::as_str)
            .and_then(|saved| options.iter().position(|&(value, _)| value == saved))
            .unwrap_or(default)
    };
    let font_size = root
        .get("fontSize")
        .and_then(Value::as_u64)
        .and_then(|saved| {
            FONT_SIZE_OPTIONS
                .iter()
                .position(|&(size, _)| u64::from(size) == saved)
        })
        .unwrap_or(defaults.font_size);
    Ok(AppearancePreferences {
        motion_level: text_option("motionLevel", &MOTION_OPTIONS, defaults.motion_level),
        font_family: text_option("fontFamily", &FONT_FAMILY_OPTIONS, defaults.font_family),
        font_size,
        text_reveal_style: text_option(
            "textRevealStyle",
            &TEXT_REVEAL_OPTIONS,
            defaults.text_reveal_style,
        ),
        loading_style: text_option("loadingStyle", &LOADING_OPTIONS, defaults.loading_style),
    })
}

pub fn save_appearance_preferences(settings: &AppearancePreferences) -> Result<(), String> {
    let value_error = "外观与动效设置值无效。";
    let &(motion_level, _) = MOTION_OPTIONS
        .get(settings.motion_level)
        .ok_or(value_error)?;
    let &(font_family, _) = FONT_FAMILY_OPTIONS
        .get(settings.font_family)
        .ok_or(value_error)?;
    let &(font_size, _) = FONT_SIZE_OPTIONS
        .get(settings.font_size)
        .ok_or(value_error)?;
    let &(text_reveal_style, _) = TEXT_REVEAL_OPTIONS
        .get(settings.text_reveal_style)
        .ok_or(value_error)?;
    let &(loading_style, _) = LOADING_OPTIONS
        .get(settings.loading_style)
        .ok_or(value_error)?;

    let _guard = SAVE_LOCK.lock().map_err(|_| "设置保存状态不可用。")?;
    let path = config_path()?;
    let (original, mut document) = match read_document(&path)? {
        Some((bytes, document)) => (Some(bytes), document),
        None => (None, json!({})),
    };
    let root = document
        .as_object_mut()
        .ok_or("设置文件的根节点必须是对象。")?;
    reject_legacy_plaintext_keys(root)?;
    root.insert("motionLevel".into(), json!(motion_level));
    root.insert("fontFamily".into(), json!(font_family));
    root.insert("fontSize".into(), json!(font_size));
    root.insert("textRevealStyle".into(), json!(text_reveal_style));
    root.insert("loadingStyle".into(), json!(loading_style));
    let bytes = serde_json::to_vec_pretty(&document).map_err(|_| "无法编码设置。")?;
    let staged = StagedConfig::create(&path, &bytes)?;
    ensure_unchanged(&path, original.as_deref())?;
    staged.replace(&path)
}

pub fn load_sidebar_collapsed() -> bool {
    let Ok(path) = sidebar_state_path() else {
        return true;
    };
    !matches!(read_bytes(&path), Ok(Some(bytes)) if bytes == b"false")
}

pub fn save_sidebar_collapsed(collapsed: bool) -> Result<(), String> {
    let path = sidebar_state_path()?;
    let bytes = if collapsed { "true" } else { "false" };
    StagedConfig::create(&path, bytes.as_bytes())?.replace(&path)
}

pub fn load_general_preferences() -> Result<LoadedGeneralPreferences, String> {
    let path = config_path()?;
    let Some((_, document)) = read_document(&path)? else {
        return Ok(default_general_preferences(false));
    };
    let root = document.as_object().ok_or("设置文件的根节点必须是对象。")?;
    let string = |key: &str, default: &str| {
        root.get(key)
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_owned()
    };
    let bool_value =
        |key: &str, default: bool| root.get(key).and_then(Value::as_bool).unwrap_or(default);
    let rate = root
        .get("ttsRate")
        .and_then(Value::as_f64)
        .map(|value| value as f32)
        .unwrap_or(1.0);
    let configured = read_tts_key()?.is_some_and(|key| !key.trim().is_empty());
    Ok(LoadedGeneralPreferences {
        preferences: GeneralPreferences {
            selection_toolbar: bool_value("enabled", true),
            target_language: string("targetLanguage", "中文（简体）"),
            dictionary_ai_mode: string("dictionaryAiMode", "auto"),
            reading_engine: string("readingEngine", "system"),
            tts_base_url: string("ttsBaseUrl", "https://api.openai.com/v1"),
            tts_model: string("ttsModel", "tts-1"),
            tts_voice_us: string("ttsVoiceUs", "Beth_v3.1"),
            tts_voice_uk: string("ttsVoiceUk", ""),
            tts_accent: string("ttsAccent", "us"),
            tts_rate: if [0.5, 1.0, 1.5].contains(&rate) {
                rate
            } else {
                1.0
            },
            tts_auto_pronounce: bool_value("ttsAutoPronounce", false),
            tts_hover_pronounce: bool_value("ttsHoverPronounce", false),
        },
        tts_api_key_configured: configured,
    })
}

fn default_general_preferences(tts_api_key_configured: bool) -> LoadedGeneralPreferences {
    LoadedGeneralPreferences {
        preferences: GeneralPreferences {
            selection_toolbar: true,
            target_language: "中文（简体）".into(),
            dictionary_ai_mode: "auto".into(),
            reading_engine: "system".into(),
            tts_base_url: "https://api.openai.com/v1".into(),
            tts_model: "tts-1".into(),
            tts_voice_us: "Beth_v3.1".into(),
            tts_voice_uk: String::new(),
            tts_accent: "us".into(),
            tts_rate: 1.0,
            tts_auto_pronounce: false,
            tts_hover_pronounce: false,
        },
        tts_api_key_configured,
    }
}

pub fn save_general_preferences(
    settings: &GeneralPreferences,
    key_change: TtsKeyChange,
) -> Result<(), String> {
    if !matches!(settings.reading_engine.as_str(), "system" | "tts-api")
        || !matches!(settings.dictionary_ai_mode.as_str(), "auto" | "manual")
        || ![0.5_f32, 1.0, 1.5].contains(&settings.tts_rate)
    {
        return Err("常规偏好设置值无效。".into());
    }
    if matches!(&key_change, TtsKeyChange::Set(key) if key.trim().is_empty()) {
        return Err("TTS API 密钥不能为空。".into());
    }
    let _guard = SAVE_LOCK.lock().map_err(|_| "设置保存状态不可用。")?;
    let path = config_path()?;
    let (original, mut document) = match read_document(&path)? {
        Some((bytes, document)) => (Some(bytes), document),
        None => (None, json!({})),
    };
    let root = document
        .as_object_mut()
        .ok_or("设置文件的根节点必须是对象。")?;
    reject_legacy_plaintext_keys(root)?;
    root.insert("enabled".into(), json!(settings.selection_toolbar));
    root.insert("targetLanguage".into(), json!(settings.target_language));
    root.insert(
        "dictionaryAiMode".into(),
        json!(settings.dictionary_ai_mode),
    );
    root.insert("readingEngine".into(), json!(settings.reading_engine));
    root.insert("ttsBaseUrl".into(), json!(settings.tts_base_url.trim()));
    root.insert("ttsModel".into(), json!(settings.tts_model.trim()));
    root.insert("ttsVoiceUs".into(), json!(settings.tts_voice_us.trim()));
    root.insert("ttsVoiceUk".into(), json!(settings.tts_voice_uk.trim()));
    root.insert("ttsAccent".into(), json!(settings.tts_accent));
    root.insert("ttsRate".into(), json!(settings.tts_rate));
    root.insert(
        "ttsAutoPronounce".into(),
        json!(settings.tts_auto_pronounce),
    );
    root.insert(
        "ttsHoverPronounce".into(),
        json!(settings.tts_hover_pronounce),
    );
    let bytes = serde_json::to_vec_pretty(&document).map_err(|_| "无法编码设置。")?;
    let staged = StagedConfig::create(&path, &bytes)?;
    ensure_unchanged(&path, original.as_deref())?;
    let old_key = match key_change {
        TtsKeyChange::Keep => None,
        _ => read_tts_key()?,
    };
    match &key_change {
        TtsKeyChange::Keep => {}
        TtsKeyChange::Set(key) => write_tts_key(Some(key.trim()))?,
        TtsKeyChange::Clear => write_tts_key(None)?,
    }
    if let Err(error) =
        ensure_unchanged(&path, original.as_deref()).and_then(|()| staged.replace(&path))
    {
        if !matches!(key_change, TtsKeyChange::Keep) && write_tts_key(old_key.as_deref()).is_err() {
            return Err(format!(
                "{error} Windows 凭据恢复失败，请检查 TTS 密钥状态。"
            ));
        }
        return Err(error);
    }
    Ok(())
}

pub fn read_tts_key() -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        let entry = keyring::Entry::new("com.minitrans.desktop", "tts-api-key")
            .map_err(|_| "无法访问 Windows 凭据管理器。".to_string())?;
        return match entry.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err("无法从 Windows 凭据管理器读取 TTS 密钥。".into()),
        };
    }
    #[cfg(not(windows))]
    Err("当前平台未配置系统凭据存储。".into())
}

fn write_tts_key(key: Option<&str>) -> Result<(), String> {
    #[cfg(windows)]
    {
        let entry = keyring::Entry::new("com.minitrans.desktop", "tts-api-key")
            .map_err(|_| "无法访问 Windows 凭据管理器。".to_string())?;
        return if let Some(key) = key {
            entry
                .set_password(key)
                .map_err(|_| "无法保存 TTS 密钥。".into())
        } else {
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(_) => Err("无法清除 TTS 密钥。".into()),
            }
        };
    }
    #[cfg(not(windows))]
    Err("当前平台未配置系统凭据存储。".into())
}

pub fn load_system_prompt() -> Result<String, String> {
    let path = config_path()?;
    let Some((_, document)) = read_document(&path)? else {
        return Ok(DEFAULT_SYSTEM_PROMPT.to_string());
    };
    let root = document.as_object().ok_or("设置文件的根节点必须是对象。")?;
    Ok(root
        .get("systemPrompt")
        .and_then(Value::as_str)
        .filter(|prompt| !prompt.is_empty())
        .unwrap_or(DEFAULT_SYSTEM_PROMPT)
        .to_string())
}

pub fn save_system_prompt(prompt: &str) -> Result<(), String> {
    let _guard = SAVE_LOCK.lock().map_err(|_| "设置保存状态不可用。")?;
    let path = config_path()?;
    let (original, mut document) = match read_document(&path)? {
        Some((bytes, document)) => (Some(bytes), document),
        None => (None, json!({})),
    };
    let root = document
        .as_object_mut()
        .ok_or("设置文件的根节点必须是对象。")?;
    reject_legacy_plaintext_keys(root)?;
    root.insert("systemPrompt".into(), json!(prompt));
    let bytes = serde_json::to_vec_pretty(&document).map_err(|_| "无法编码设置。")?;
    let staged = StagedConfig::create(&path, &bytes)?;
    ensure_unchanged(&path, original.as_deref())?;
    staged.replace(&path)
}

pub fn load(mode: Option<&str>) -> Result<Option<ApiSettings>, String> {
    let path = config_path()?;
    let Some((_, document)) = read_document(&path)? else {
        return Ok(None);
    };
    let root = document.as_object().ok_or("设置文件的根节点必须是对象。")?;
    let active_mode = root
        .get("apiMode")
        .and_then(Value::as_str)
        .filter(|mode| supported_mode(mode))
        .unwrap_or(DEFAULT_MODE);
    let mode = mode.unwrap_or(active_mode);
    if !supported_mode(mode) {
        return Err("未知的 API 模式。".into());
    }

    let profile = match root.get("apiProfiles") {
        Some(profiles) => profiles
            .as_object()
            .ok_or("设置文件的 apiProfiles 必须是对象。")?
            .get(mode)
            .map(|value| value.as_object().ok_or("当前模式的配置必须是对象。"))
            .transpose()?,
        None => None,
    };
    if mode != active_mode && profile.is_none() {
        return Ok(None);
    }

    let root_value = |key: &str| (mode == active_mode).then(|| root.get(key)).flatten();
    let profile_value = |key: &str| profile.and_then(|profile| profile.get(key));
    let text = |key: &str| {
        profile_value(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| root_value(key).and_then(Value::as_str).map(str::trim))
            .unwrap_or_default()
            .to_owned()
    };
    Ok(Some(ApiSettings {
        mode: mode.to_owned(),
        host: text("apiHost"),
        path: text("apiPath"),
        model: text("model"),
        reasoning_enabled: profile_value("reasoningEnabled")
            .and_then(Value::as_bool)
            .or_else(|| root_value("reasoningEnabled").and_then(Value::as_bool))
            .unwrap_or(false),
        models: profile_value("models")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_owned)
            .collect(),
    }))
}

#[cfg(windows)]
pub fn read_key(mode: &str) -> Result<Option<String>, String> {
    let entry = credential_entry(mode)?;
    match entry.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err("无法从 Windows 凭据管理器读取密钥。".into()),
    }
}

#[cfg(not(windows))]
pub fn read_key(_: &str) -> Result<Option<String>, String> {
    Err("当前平台未配置系统凭据存储。".into())
}

pub fn save(settings: &ApiSettings, key_change: KeyChange) -> Result<(), String> {
    if !supported_mode(&settings.mode) {
        return Err("未知的 API 模式。".into());
    }
    if settings.host.trim().is_empty() {
        return Err("请填写 API 主机。".into());
    }
    if settings.model.trim().is_empty() {
        return Err("请填写模型名称。".into());
    }
    let replacement_key = match &key_change {
        KeyChange::Keep | KeyChange::Clear => None,
        KeyChange::Set(key) if key.trim().is_empty() => return Err("请填写 API 密钥。".into()),
        KeyChange::Set(key) => Some(key.trim()),
    };

    let _guard = SAVE_LOCK.lock().map_err(|_| "设置保存状态不可用。")?;
    let path = config_path()?;
    let (original, mut document) = match read_document(&path)? {
        Some((bytes, document)) => (Some(bytes), document),
        None => (None, json!({})),
    };
    let root = document
        .as_object_mut()
        .ok_or("设置文件的根节点必须是对象。")?;
    update_fields(root, settings);
    {
        let profiles = root
            .entry("apiProfiles")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or("设置文件的 apiProfiles 必须是对象。")?;
        let profile = profiles
            .entry(settings.mode.as_str())
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or("当前模式的配置必须是对象。")?;
        update_fields(profile, settings);
        profile.insert("models".into(), json!(settings.models));
    }
    reject_legacy_plaintext_keys(root)?;

    let bytes = serde_json::to_vec_pretty(&document).map_err(|_| "无法编码设置。")?;
    let staged = StagedConfig::create(&path, &bytes)?;
    ensure_unchanged(&path, original.as_deref())?;

    if matches!(key_change, KeyChange::Keep) {
        return staged.replace(&path);
    }

    let old_key = read_key(&settings.mode)?;
    write_key(&settings.mode, replacement_key)?;
    let committed =
        ensure_unchanged(&path, original.as_deref()).and_then(|()| staged.replace(&path));
    if let Err(error) = committed {
        return if write_key(&settings.mode, old_key.as_deref()).is_ok() {
            Err(error)
        } else {
            Err(format!(
                "{error} Windows 凭据恢复失败，请检查该模式的密钥状态。"
            ))
        };
    }
    Ok(())
}

fn supported_mode(mode: &str) -> bool {
    matches!(
        mode,
        "openai-chat" | "openai-responses" | "claude" | "gemini" | "youdao"
    )
}

fn update_fields(fields: &mut Map<String, Value>, settings: &ApiSettings) {
    fields.insert("apiMode".into(), json!(settings.mode));
    fields.insert("apiHost".into(), json!(settings.host.trim()));
    fields.insert("apiPath".into(), json!(settings.path.trim()));
    fields.insert("model".into(), json!(settings.model.trim()));
    fields.insert("reasoningEnabled".into(), json!(settings.reasoning_enabled));
}

fn reject_legacy_plaintext_keys(root: &Map<String, Value>) -> Result<(), String> {
    let contains_key = |fields: &Map<String, Value>| {
        ["apiKey", "ttsApiKey"].iter().any(|field| {
            fields.get(*field).is_some_and(|value| {
                !value.is_null() && value.as_str().is_none_or(|text| !text.trim().is_empty())
            })
        })
    };
    let profile_contains_key = root
        .get("apiProfiles")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|profiles| profiles.values())
        .filter_map(Value::as_object)
        .any(contains_key);
    if contains_key(root) || profile_contains_key {
        return Err(
            "现有设置仍含旧版明文 API 密钥。请先通过旧版迁移至 Windows 凭据管理器，再保存设置。"
                .into(),
        );
    }
    Ok(())
}

pub fn legacy_cache_directory() -> Option<PathBuf> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CacheDirectory {
        custom_cache_dir: Option<String>,
    }
    let raw = read_bytes(&config_path().ok()?).ok()??;
    let raw = raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&raw);
    let configured = serde_json::from_slice::<CacheDirectory>(raw)
        .ok()?
        .custom_cache_dir?;
    let path = configured.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn config_path() -> Result<PathBuf, String> {
    let local_data = std::env::var_os("LOCALAPPDATA")
        .filter(|path| !path.is_empty())
        .ok_or("无法定位本机设置目录。")?;
    Ok(PathBuf::from(local_data)
        .join("MiniTrans")
        .join("config.json"))
}

fn sidebar_state_path() -> Result<PathBuf, String> {
    Ok(config_path()?.with_file_name("gpui-sidebar-collapsed"))
}

fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err("无法读取本机设置文件。".into()),
    }
}

fn read_document(path: &Path) -> Result<Option<(Vec<u8>, Value)>, String> {
    let Some(bytes) = read_bytes(path)? else {
        return Ok(None);
    };
    let content = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    let document = serde_json::from_slice(content).map_err(|_| "设置文件不是有效的 JSON。")?;
    Ok(Some((bytes, document)))
}

fn ensure_unchanged(path: &Path, original: Option<&[u8]>) -> Result<(), String> {
    if read_bytes(path)?.as_deref() != original {
        return Err("设置文件已被其他程序更新，请重试保存。".into());
    }
    Ok(())
}

struct StagedConfig(PathBuf);

impl StagedConfig {
    fn create(path: &Path, bytes: &[u8]) -> Result<Self, String> {
        let directory = path.parent().ok_or("本机设置文件没有父目录。")?;
        fs::create_dir_all(directory).map_err(|_| "无法准备本机设置目录。")?;
        let (staged, mut file) = Self::open(directory)?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| "无法写入本机设置的临时文件。")?;
        Ok(staged)
    }

    fn open(directory: &Path) -> Result<(Self, File), String> {
        loop {
            let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!(".minitrans-gpui-{}-{id}.tmp", std::process::id()));
            match OpenOptions::new().create_new(true).write(true).open(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(_) => return Err("无法创建本机设置的临时文件。".into()),
            }
        }
    }

    fn replace(self, path: &Path) -> Result<(), String> {
        fs::rename(&self.0, path).map_err(|_| "无法替换本机设置文件。".into())
    }
}

impl Drop for StagedConfig {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(windows)]
fn credential_entry(mode: &str) -> Result<keyring::Entry, String> {
    if !supported_mode(mode) {
        return Err("未知的 API 模式。".into());
    }
    keyring::Entry::new("com.minitrans.desktop", &format!("api-key:{mode}"))
        .map_err(|_| "无法访问 Windows 凭据管理器。".into())
}

#[cfg(windows)]
fn write_key(mode: &str, key: Option<&str>) -> Result<(), String> {
    let entry = credential_entry(mode)?;
    if let Some(key) = key {
        return entry
            .set_password(key)
            .map_err(|_| "无法将密钥保存到 Windows 凭据管理器。".into());
    }
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err("无法从 Windows 凭据管理器删除密钥。".into()),
    }
}

#[cfg(not(windows))]
fn write_key(_: &str, _: Option<&str>) -> Result<(), String> {
    Err("当前平台未配置系统凭据存储。".into())
}
