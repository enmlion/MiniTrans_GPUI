use crate::{explanation_cache, model_client, settings_store};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

const GRAMMAR_PROMPT: &str = r#"你是英语句法分析老师。请分析用户给出的英文长句，只输出合法 JSON，禁止 Markdown 围栏。固定结构为 {"tool":"grammar","markdown":"..."}。markdown 必须包含三个三级标题：`### 句子主干`、`### 修饰成分`、`### 直译与意译`。第一部分标出主语、谓语、宾语或表语并简译主干。第二部分用简洁列表说明从句、非谓语、插入语或同位语修饰谁、起什么作用。第三部分同时给出紧扣结构的直译与自然意译。遇到倒装、省略或非谓语结构时，简明说明它们在句中的作用。只分析句法，不重新翻译或改写整段。"#;
const UPGRADE_PROMPT: &str = r#"你是中英文写作老师。保留原句核心意思，不添加无关信息。只输出合法 JSON，禁止 Markdown 围栏，结构为 {"tool":"upgrade","versions":[{"label":"版本 A","text":"...","explanation":"..."},{"label":"版本 B","text":"...","explanation":"..."}]}。必须且只能给两个升级版本。版本 A 是自然地道的进阶表达，适合日常书面语。版本 B 稍显正式、凝练，适当使用准确的词汇替换或句式。每个 explanation 用一至两句中文点出改进之处。若输入为中文，两版 text 必须是英文；若输入为英文，两版 text 仍为英文。严禁只返回原句或单词。"#;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SentenceToolKind {
    Grammar,
    Upgrade,
}

impl SentenceToolKind {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Grammar => "语法拆解",
            Self::Upgrade => "写作升级",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Grammar => "grammar",
            Self::Upgrade => "upgrade",
        }
    }

    fn prompt(self) -> &'static str {
        match self {
            Self::Grammar => GRAMMAR_PROMPT,
            Self::Upgrade => UPGRADE_PROMPT,
        }
    }
}

#[derive(Debug)]
pub(crate) enum SentenceToolResult {
    Grammar(String),
    Upgrade([WritingUpgrade; 2]),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct WritingUpgrade {
    pub(crate) label: String,
    pub(crate) text: String,
    pub(crate) explanation: String,
}

#[derive(Deserialize, Serialize)]
struct ToolResponse {
    tool: String,
    #[serde(default)]
    markdown: Option<String>,
    #[serde(default)]
    versions: Vec<WritingUpgrade>,
}

pub(crate) fn run(
    kind: SentenceToolKind,
    text: &str,
    mode: &str,
    cancelled: &AtomicBool,
) -> Result<SentenceToolResult, String> {
    let check_cancelled = || {
        if cancelled.load(Ordering::Acquire) {
            return Err("句子快捷工具已取消。".to_string());
        }
        Ok(())
    };
    check_cancelled()?;
    let text = text.trim();
    validate_input(kind, text, mode)?;
    let mut settings =
        settings_store::load(Some(mode))?.ok_or("当前 API 模式没有已保存的连接设置。")?;
    if mode == "gemini" && settings.path.contains("{model}") {
        let model = settings.model.trim();
        let model = model.strip_prefix("models/").unwrap_or(model);
        if model.is_empty()
            || matches!(model, "." | "..")
            || !model
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err("Gemini 模型名称无效。".into());
        }
        // The legacy cache key uses the endpoint after model substitution.
        settings.path = settings.path.replace("{model}", model);
    }
    let endpoint = explanation_cache::endpoint(&settings)?;
    let tool = kind.id();
    let cache_query = format!("sentence-tool:{tool}:{text}");
    let cache_key = explanation_cache::cache_key(
        mode,
        "句子快捷工具",
        &format!("high:{tool}"),
        &settings.model,
        &endpoint,
        &cache_query,
    );
    check_cancelled()?;
    let cached = explanation_cache::cached_explanation(&cache_key)?;
    check_cancelled()?;
    if let Some(cached) = cached
        && let Ok((result, _)) = parse_response(kind, &cached)
    {
        check_cancelled()?;
        return Ok(result);
    }

    check_cancelled()?;
    let credential = settings_store::read_key(mode)?
        .filter(|value| !value.trim().is_empty())
        .ok_or("请先在设置中填写并保存 API 密钥。")?;
    let mut response = String::new();
    model_client::stream_translation_with_cancel(
        mode,
        &settings.host,
        &settings.path,
        &settings.model,
        settings.reasoning_enabled,
        kind.prompt(),
        text,
        &credential,
        check_cancelled,
        |delta| response.push_str(&delta),
    )?;
    check_cancelled()?;
    let (result, normalized) = parse_response(kind, &response)?;
    if let Ok(serialized) = serde_json::to_string(&normalized) {
        check_cancelled()?;
        let _ = explanation_cache::save_explanation(&cache_key, &cache_query, &serialized);
    }
    check_cancelled()?;
    Ok(result)
}

fn validate_input(kind: SentenceToolKind, text: &str, mode: &str) -> Result<(), String> {
    let chinese = text
        .chars()
        .any(|ch| matches!(ch as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff));
    let english = !chinese
        && text.split_whitespace().nth(1).is_some()
        && text.chars().any(|ch| ch.is_ascii_alphabetic());
    match kind {
        SentenceToolKind::Grammar if !english => return Err("语法拆解仅适用于英文句子。".into()),
        SentenceToolKind::Upgrade if !chinese && !english => {
            return Err("写作升级仅适用于中文或英文句子。".into());
        }
        _ => {}
    }
    if mode == "youdao" {
        return Err(
            "句子快捷工具需要大模型 API，请切换到 OpenAI 兼容、Claude 或 Gemini 服务。".into(),
        );
    }
    Ok(())
}

fn parse_response(
    kind: SentenceToolKind,
    response: &str,
) -> Result<(SentenceToolResult, ToolResponse), String> {
    let start = response.find('{').ok_or("工具响应缺少 JSON 对象。")?;
    let end = response.rfind('}').ok_or("工具响应缺少 JSON 结束符。")?;
    let json = response
        .get(start..=end)
        .ok_or("工具响应格式不正确，请重试。")?;
    let mut normalized: ToolResponse =
        serde_json::from_str(json).map_err(|_| "工具响应格式不正确，请重试。")?;
    if normalized.tool != kind.id() {
        return Err("工具响应类型不匹配，请重试。".into());
    }
    if let Some(markdown) = &mut normalized.markdown {
        *markdown = markdown.trim().to_owned();
    }
    for version in &mut normalized.versions {
        version.label = version.label.trim().to_owned();
        version.text = version.text.trim().to_owned();
        version.explanation = version.explanation.trim().to_owned();
    }
    let result = match kind {
        SentenceToolKind::Grammar => {
            let markdown = normalized
                .markdown
                .as_deref()
                .filter(|text| !text.is_empty());
            SentenceToolResult::Grammar(
                markdown
                    .ok_or("语法拆解未返回有效内容，请重试。")?
                    .to_owned(),
            )
        }
        SentenceToolKind::Upgrade => {
            let [first, second] = normalized.versions.as_slice() else {
                return Err("写作升级未返回两个完整版本，请重试。".into());
            };
            if [first, second].into_iter().any(|version| {
                version.label.is_empty()
                    || version.text.is_empty()
                    || version.explanation.is_empty()
            }) {
                return Err("写作升级未返回两个完整版本，请重试。".into());
            }
            SentenceToolResult::Upgrade([first.clone(), second.clone()])
        }
    };
    Ok((result, normalized))
}

#[cfg(test)]
mod tests {
    use super::*;
    use SentenceToolKind::{Grammar, Upgrade};

    #[test]
    fn grammar_requires_an_english_candidate_and_upgrade_also_allows_han() {
        assert!(validate_input(Grammar, "We agree.", "openai-chat").is_ok());
        assert!(validate_input(Upgrade, "我们同意。", "openai-chat").is_ok());
        assert!(validate_input(Upgrade, "We agree.", "openai-chat").is_ok());
        for invalid in ["word", "", "42 17", "We 同意"] {
            assert!(validate_input(Grammar, invalid, "openai-chat").is_err());
        }
        assert!(validate_input(Upgrade, "word", "openai-chat").is_err());
        assert_eq!(
            validate_input(Upgrade, "我们同意。", "youdao").unwrap_err(),
            "句子快捷工具需要大模型 API，请切换到 OpenAI 兼容、Claude 或 Gemini 服务。"
        );
    }

    #[test]
    fn grammar_extracts_and_normalizes_the_json_envelope() {
        let (result, normalized) = parse_response(
            Grammar,
            "prefix\n```json\n{\"tool\":\"grammar\",\"markdown\":\"  ### 句子主干  \"}\n```",
        )
        .unwrap();
        assert!(matches!(result, SentenceToolResult::Grammar(text) if text == "### 句子主干"));
        assert_eq!(
            serde_json::to_value(normalized).unwrap(),
            serde_json::json!({"tool": "grammar", "markdown": "### 句子主干", "versions": []})
        );
        assert!(parse_response(Grammar, r#"{"tool":"grammar","markdown":" "}"#).is_err());
        assert!(parse_response(Grammar, r#"{"tool":"upgrade","markdown":"valid"}"#).is_err());
        assert!(parse_response(Grammar, "} reversed {").is_err());
    }

    #[test]
    fn upgrade_requires_exactly_two_complete_versions() {
        let response = serde_json::json!({
            "tool": "upgrade",
            "versions": [
                {"label": " 版本 A ", "text": " We agree. ", "explanation": " 简洁。 "},
                {"label": " 版本 B ", "text": " We are in agreement. ", "explanation": " 稍正式。 "}
            ]
        });
        let (result, normalized) = parse_response(Upgrade, &response.to_string()).unwrap();
        let SentenceToolResult::Upgrade([first, second]) = result else {
            panic!("expected an upgrade response");
        };
        assert_eq!(first.label, "版本 A");
        assert_eq!(second.text, "We are in agreement.");
        assert_eq!(second.explanation, "稍正式。");
        let normalized = serde_json::to_value(normalized).unwrap();
        assert!(normalized["markdown"].is_null());
        assert_eq!(normalized["versions"][0]["text"], "We agree.");

        let mut invalid = response.clone();
        invalid["versions"][1]["explanation"] = " ".into();
        assert!(parse_response(Upgrade, &invalid.to_string()).is_err());
        let mut invalid = response;
        let versions = invalid["versions"].as_array_mut().unwrap();
        let extra = versions[0].clone();
        versions.push(extra);
        assert!(parse_response(Upgrade, &invalid.to_string()).is_err());
    }

    #[test]
    fn already_cancelled_requests_stop_before_work() {
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            run(Grammar, "", "youdao", &cancelled).unwrap_err(),
            "句子快捷工具已取消。"
        );
    }
}
