use crate::{
    dictionary, explanation_cache, model_client,
    settings_store::{self, ApiSettings},
};
use sha2::{Digest, Sha256};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) struct TranslationResult {
    pub text: String,
    pub cached: bool,
}

pub(crate) fn translate(
    text: &str,
    target: &str,
    force_refresh: bool,
    cancelled: &AtomicBool,
    mut on_delta: impl FnMut(String),
) -> Result<TranslationResult, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("没有可翻译的文本。".into());
    }
    check_cancelled(cancelled)?;
    let (target, label) = translation_target(target);
    let settings = settings_store::load(None)?.ok_or("请先保存翻译接口设置。")?;
    let endpoint = translation_endpoint(&settings)?;
    let sentence = is_sentence_selection(text);
    let chinese_word = !sentence && target == "en" && contains_han(text);
    let prompt = if sentence {
        selection_sentence_prompt(label)
    } else if chinese_word {
        selection_chinese_word_prompt()
    } else if target != "zh-CN" {
        selection_target_word_prompt(label)
    } else {
        let configured = settings_store::load_system_prompt()?;
        let template = if configured.trim().is_empty() {
            settings_store::DEFAULT_SYSTEM_PROMPT
        } else {
            configured.trim()
        };
        template.replace("{target_lang}", label)
    };
    let (cache_key, cache_query) = translation_cache_key(
        &settings,
        endpoint.as_str(),
        text,
        target,
        sentence,
        &prompt,
    );

    if !force_refresh {
        if let Some(cached) = explanation_cache::cached_explanation(&cache_key)? {
            check_cancelled(cancelled)?;
            return Ok(TranslationResult {
                text: cached,
                cached: true,
            });
        }
        if target == "zh-CN" && !sentence && text.bytes().all(|byte| byte.is_ascii_alphabetic()) {
            if let Some(card) = cached_dictionary_word_card(&settings, endpoint.as_str(), text)? {
                check_cancelled(cancelled)?;
                let _ = explanation_cache::save_explanation(&cache_key, &cache_query, &card);
                return Ok(TranslationResult {
                    text: card,
                    cached: true,
                });
            }
        }
    }

    check_cancelled(cancelled)?;
    let credential = settings_store::read_key(&settings.mode)?
        .filter(|value| !value.trim().is_empty())
        .ok_or("请先在设置中填写并保存 API 密钥。")?;
    check_cancelled(cancelled)?;
    let mut translated = String::new();
    if settings.mode == "youdao" {
        translated = translate_youdao(endpoint, &settings.model, &credential, text, target)?;
        check_cancelled(cancelled)?;
        on_delta(translated.clone());
    } else {
        let model = settings.model.trim();
        let request_model = if settings.mode == "gemini" {
            model.strip_prefix("models/").unwrap_or(model)
        } else {
            model
        };
        model_client::stream_translation_with_cancel(
            &settings.mode,
            &settings.host,
            &settings.path,
            request_model,
            settings.reasoning_enabled,
            &prompt,
            text,
            &credential,
            || check_cancelled(cancelled),
            |delta| {
                if !cancelled.load(Ordering::Acquire) {
                    translated.push_str(&delta);
                    on_delta(delta);
                }
            },
        )?;
    }
    check_cancelled(cancelled)?;
    if translated.trim().is_empty() {
        return Err("翻译服务未返回文本。".into());
    }
    let save = explanation_cache::save_explanation(&cache_key, &cache_query, &translated);
    if force_refresh {
        save?;
    }
    Ok(TranslationResult {
        text: translated,
        cached: false,
    })
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("翻译请求已取消。".into());
    }
    Ok(())
}

fn translation_target(target: &str) -> (&'static str, &'static str) {
    match target {
        "en" | "English" | "英语" => ("en", "英语"),
        "ja" | "日本語" | "日语" => ("ja", "日语"),
        "ko" | "한국어" | "韩语" => ("ko", "韩语"),
        "fr" | "法语" => ("fr", "法语"),
        "de" | "德语" => ("de", "德语"),
        _ => ("zh-CN", "中文（简体）"),
    }
}

fn selection_sentence_prompt(target_language: &str) -> String {
    format!(
        "你是专业翻译。请把用户提供的完整句子或段落准确翻译成{target_language}，保留原意、语气和标点。只输出完整译文，不要做词典释义、词性分析、例句、词汇解释或源语言改写。"
    )
}

fn selection_chinese_word_prompt() -> String {
    "你是中英双语词典助手。用户输入的是一个中文单词或简短词语，请给出最常用、最自然的英文对应表达。严格按以下纯文本 Markdown 结构输出，不写开场白、结尾、代码围栏或无关说明。第一行必须只写 1 到 3 个英文词头，全部使用小写，多个词头用逗号分隔。之后依次输出词性、英式和美式音标、简洁中文释义、最多 3 条常见英文搭配及中文释义、1 条英文例句及中文译文。音标不可臆造，不确定时填写“暂无”。\n\n词性：v. / n.\n音标：英 /.../  美 /.../\n释义：简洁的中文核心释义\n常见搭配：\n- **英文搭配** — 中文释义\n- **英文搭配** — 中文释义\n例句：English example.（中文译文）\n\n词性标签使用常见缩写。搭配与例句必须自然、准确，避免重复释义。".to_owned()
}

fn selection_target_word_prompt(target_language: &str) -> String {
    format!(
        "You are a concise multilingual dictionary assistant. The requested target language is {target_language}. The user selected one word or a short expression. Give the most natural equivalent in the requested target language and write all definitions, collocations, and example translations in that language. Do not assume Chinese or English is the target, and do not force lowercase or Latin-script headwords. Use a compact entry with the preferred target-language headword first, followed by part of speech, pronunciation when reliable, a concise definition, up to three common collocations, and one natural example with its translation. Omit uncertain pronunciation rather than inventing it. Do not add greetings, code fences, or unrelated commentary."
    )
}

fn contains_han(text: &str) -> bool {
    text.chars()
        .any(|ch| matches!(ch as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff))
}

// App.tsx used this classification when dispatching a selection translation.
fn is_sentence_selection(text: &str) -> bool {
    let han = text
        .chars()
        .filter(|ch| matches!(*ch as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff))
        .count();
    if han >= 8 || (han >= 4 && text.contains(['，', '。', '！', '？', '；', '：', '、'])) {
        return true;
    }
    if text.contains(['.', '!', '?', '。', '！', '？', '；'])
        && text
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .take(2)
            .count()
            == 2
    {
        return true;
    }
    let normalized = text
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if matches!(
        normalized.as_str(),
        "a lot of"
            | "as well as"
            | "according to"
            | "because of"
            | "by the way"
            | "in front of"
            | "look forward to"
            | "once upon a time"
            | "out of date"
            | "take care of"
            | "the day before"
    ) {
        return false;
    }
    let mut words = 0;
    let mut previous_letter = false;
    let mut chars = normalized.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_lowercase() {
            words += usize::from(!previous_letter);
            previous_letter = true;
        } else {
            previous_letter = previous_letter
                && matches!(ch, '\'' | '’' | '-')
                && chars.peek().is_some_and(char::is_ascii_lowercase);
        }
    }
    words >= 3
}

fn translation_endpoint(settings: &ApiSettings) -> Result<reqwest::Url, String> {
    if settings.mode == "youdao" {
        return reqwest::Url::parse("https://openapi.youdao.com/api")
            .map_err(|_| "有道 API 地址无效。".into());
    }
    let path = settings.path.trim();
    if !path.starts_with('/') || path.starts_with("//") || path.contains('\\') {
        return Err("API 路径须以单个 / 开头。".into());
    }
    let host = reqwest::Url::parse(settings.host.trim()).map_err(|_| "API 主机不是有效的网址。")?;
    if host.query().is_some() || host.fragment().is_some() {
        return Err("API 主机不能包含查询参数或片段。".into());
    }
    let mut raw = format!("{}{}", settings.host.trim().trim_end_matches('/'), path);
    if settings.mode == "gemini" && raw.contains("{model}") {
        let model = settings.model.trim();
        let model = model.strip_prefix("models/").unwrap_or(model);
        if matches!(model, "" | "." | "..")
            || !model
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err("Gemini 模型名称无效。".into());
        }
        raw = raw.replace("{model}", model);
    }
    let url = reqwest::Url::parse(&raw).map_err(|_| "完整 API 地址无效。")?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.host().is_none()
        || !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("请使用不含用户名、密码或片段的 HTTPS 地址；本机回环地址允许 HTTP。".into());
    }
    if url.query_pairs().any(|(name, _)| {
        ["key", "api_key", "apikey", "api-key", "access_token"]
            .iter()
            .any(|key| name.eq_ignore_ascii_case(key))
    }) {
        return Err("请将密钥填在 API 密钥栏，不要放在接口地址里。".into());
    }
    Ok(url)
}

fn translation_cache_key(
    settings: &ApiSettings,
    endpoint: &str,
    text: &str,
    target: &str,
    sentence: bool,
    prompt: &str,
) -> (String, String) {
    let provider = match settings.mode.as_str() {
        "openai-chat" => "OpenaiChat",
        "openai-responses" => "OpenaiResponses",
        "claude" => "Claude",
        "gemini" => "Gemini",
        "youdao" => "Youdao",
        _ => &settings.mode,
    };
    let mode = if sentence { "sentence" } else { "general" };
    let model = settings.model.trim();
    let model_hash = Sha256::digest(format!("{provider}\0{model}"));
    let mut digest = Sha256::new();
    digest.update(b"minitrans-translate-v3\0auto\0");
    digest.update(format!("{target}\0{mode}\0{endpoint}\0{prompt}\0{text}"));
    (
        format!(
            "translate:v3:auto:{target}:{mode}:{model_hash:x}:{:x}",
            digest.finalize()
        ),
        format!("translate:auto:{target}:{mode}:{model}:{text}"),
    )
}

fn cached_dictionary_word_card(
    settings: &ApiSettings,
    legacy_endpoint: &str,
    word: &str,
) -> Result<Option<String>, String> {
    let gpui_endpoint = explanation_cache::endpoint(settings)?;
    for (endpoint, direction) in [
        (legacy_endpoint, "中文（简体）"),
        (gpui_endpoint.as_str(), "英汉互译"),
        (gpui_endpoint.as_str(), "英译汉"),
        (gpui_endpoint.as_str(), "汉译英"),
    ] {
        let key = explanation_cache::cache_key(
            &settings.mode,
            direction,
            "high",
            &settings.model,
            endpoint,
            word,
        );
        let Some(explanation) = explanation_cache::cached_explanation(&key)? else {
            continue;
        };
        // Use the same read-only ECDICT lookup as the main window, including its immutable legacy fallback.
        let entry = dictionary::open_default()
            .ok()
            .and_then(|dictionary| dictionary.lookup(word).ok().flatten());
        if let Some(card) = structured_dictionary_word_card(&explanation, entry.as_ref()) {
            return Ok(Some(card));
        }
    }
    Ok(None)
}

fn dictionary_section<'a>(response: &'a str, heading: &str) -> Option<Vec<&'a str>> {
    let mut in_section = false;
    let mut paragraph = Vec::new();
    for line in response.lines().map(str::trim) {
        if line.starts_with("### ") {
            if in_section {
                break;
            }
            in_section = line.contains(heading);
        } else if in_section && !line.is_empty() {
            paragraph.push(line);
        }
    }
    (in_section && !paragraph.is_empty()).then_some(paragraph)
}

fn clean_dictionary_markdown(text: &str) -> String {
    text.replace("~~", "")
        .replace(['*', '_', '`'], "")
        .trim()
        .to_string()
}

fn structured_dictionary_word_card(
    explanation: &str,
    entry: Option<&dictionary::WordEntry>,
) -> Option<String> {
    let mut output = dictionary_section(explanation, "核心画面")?
        .into_iter()
        .map(clean_dictionary_markdown)
        .collect::<Vec<_>>()
        .join(" ");
    if output.trim().is_empty() {
        return None;
    }

    if let Some(entry) = entry {
        let definitions = dictionary::format_definitions(&entry.pos, &entry.translation)
            .into_iter()
            .filter_map(|(pos, meaning)| {
                let label = match pos.as_str() {
                    "动词" => "v.",
                    "名词" => "n.",
                    "形容词" => "adj.",
                    "副词" => "adv.",
                    "介词" => "prep.",
                    "连词" => "conj.",
                    "代词" => "pron.",
                    _ => return None,
                };
                Some(format!("{label} {}", meaning.replace(['\n', '\r'], " ")))
            })
            .take(4)
            .collect::<Vec<_>>();
        if !definitions.is_empty() {
            output.push_str(&format!("\n\n- **词性**：{}", definitions.join("；")));
        }
        let phonetic = entry.phonetic.trim().trim_matches('/');
        if !phonetic.is_empty() {
            output.push_str(&format!("\n- **音标**：/{phonetic}/"));
        }
    }

    let collocations = dictionary_section(explanation, "常见用法")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|line| {
            let line = line
                .trim_start_matches(['-', '*', ' '])
                .trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == '.')
                .trim();
            let (collocation, example) = line.split_once('—').unwrap_or((line, ""));
            let collocation = clean_dictionary_markdown(collocation);
            (!collocation.is_empty()).then(|| (collocation, clean_dictionary_markdown(example)))
        })
        .take(3)
        .collect::<Vec<_>>();
    if !collocations.is_empty() {
        output.push_str("\n- **常见搭配**：");
        for (collocation, _) in &collocations {
            output.push_str(&format!("\n  - {collocation}"));
        }
        if let Some(example) = collocations
            .iter()
            .map(|(_, example)| example)
            .find(|example| !example.is_empty())
        {
            output.push_str(&format!("\n- **例句**：{example}"));
        }
    }
    Some(output)
}

fn translate_youdao(
    endpoint: reqwest::Url,
    app_id: &str,
    secret: &str,
    input: &str,
    target: &str,
) -> Result<String, String> {
    let app_id = app_id.trim();
    if !app_id.bytes().all(|byte| byte.is_ascii_alphanumeric()) || app_id.is_empty() {
        return Err("请将有道应用 ID 填入接口设置的模型字段，并保存应用密钥。".into());
    }
    let clock = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "无法生成请求时间。")?;
    let salt = uuid::Uuid::new_v4().to_string();
    let curtime = clock.as_secs().to_string();
    let chars = input.chars().collect::<Vec<_>>();
    let sign_input = if chars.len() <= 20 {
        input.to_owned()
    } else {
        format!(
            "{}{}{}",
            chars[..10].iter().collect::<String>(),
            chars.len(),
            chars[chars.len() - 10..].iter().collect::<String>()
        )
    };
    let mut digest = Sha256::new();
    for part in [app_id, &sign_input, &salt, &curtime, secret.trim()] {
        digest.update(part.as_bytes());
    }
    let sign = format!("{:x}", digest.finalize());
    let target = if target == "zh-CN" { "zh-CHS" } else { target };
    let response = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法初始化有道翻译连接。")?
        .post(endpoint)
        .timeout(Duration::from_secs(30))
        .form(&[
            ("q", input),
            ("from", "auto"),
            ("to", target),
            ("appKey", app_id),
            ("salt", salt.as_str()),
            ("sign", sign.as_str()),
            ("signType", "v3"),
            ("curtime", curtime.as_str()),
        ])
        .send()
        .map_err(|error| {
            if error.is_timeout() {
                "有道翻译请求超时。"
            } else {
                "无法连接有道翻译服务。"
            }
        })?;
    if !response.status().is_success() {
        return Err(format!(
            "有道翻译返回 HTTP {}。",
            response.status().as_u16()
        ));
    }
    let body = model_client::read_bounded_json(
        response,
        "有道翻译响应过大。",
        "有道翻译响应不是有效 JSON。",
    )?;
    if let Some(code) = body["errorCode"].as_str().filter(|code| *code != "0") {
        return Err(match code.parse::<u32>() {
            Ok(code) => format!("有道翻译错误码：{code}。"),
            Err(_) => "有道翻译服务返回错误。".into(),
        });
    }
    body["translation"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|translation| !translation.trim().is_empty())
        .ok_or_else(|| "有道翻译没有返回译文。".into())
}
