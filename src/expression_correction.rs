use crate::{has_chinese_characters, model_client, settings_store};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

const PROMPT: &str = r#"你是英文表达校对助手。判断用户给出的英文句子或短语是否有明显语法、拼写、单复数、冠词或不自然的中式表达错误。若输入不是英文，或只是单个英文单词，返回 `{"has_error":false}`。只纠正明确错误，不要把正确、自然的表达改写成另一种风格。特别注意泛指可数名词的单复数，例如 `I like cat` 应改为 `I like cats.`。正确时只返回 JSON `{"has_error":false}`。有明显错误时只返回 JSON，格式为 `{"has_error":true,"problematic_text":"原句中出错的最短连续片段","corrected":"完整且自然的正确英文句子","reason":"用中文说明原因，1 至 2 句"}`。problematic_text 必须是用户原句中逐字出现的连续片段。不要翻译，不要 Markdown，不要添加 JSON 以外的内容。说明保持简短，必要时点明相关语法。"#;

pub(super) struct ExpressionCorrection {
    pub(super) original: String,
    pub(super) problematic_range: Option<Range<usize>>,
    pub(super) corrected: String,
    pub(super) reason: String,
}

#[derive(serde::Deserialize)]
struct ModelResponse {
    has_error: bool,
    problematic_text: Option<String>,
    corrected: Option<String>,
    reason: Option<String>,
}

pub(super) fn run(text: &str, mode: &str, cancelled: &AtomicBool) -> Option<ExpressionCorrection> {
    let text = text.trim();
    if mode == "youdao"
        || has_chinese_characters(text)
        || text.split_whitespace().nth(1).is_none()
        || !text.bytes().any(|byte| byte.is_ascii_alphabetic())
    {
        return None;
    }

    let check_cancelled = || {
        if cancelled.load(Ordering::Acquire) {
            return Err("表达纠错已取消。".to_owned());
        }
        Ok(())
    };
    check_cancelled().ok()?;
    let settings = settings_store::load(Some(mode)).ok()??;
    let credential = settings_store::read_key(mode).ok()??;
    let mut response = String::new();
    model_client::stream_translation_with_cancel(
        mode,
        &settings.host,
        &settings.path,
        &settings.model,
        settings.reasoning_enabled,
        PROMPT,
        text,
        &credential,
        check_cancelled,
        |delta| response.push_str(&delta),
    )
    .ok()?;
    check_cancelled().ok()?;
    parse(text, &response)
}

fn parse(original: &str, response: &str) -> Option<ExpressionCorrection> {
    let start = response.find('{')?;
    let end = response.rfind('}')?;
    let parsed: ModelResponse = serde_json::from_str(response.get(start..=end)?).ok()?;
    if !parsed.has_error {
        return None;
    }
    let corrected = parsed.corrected?.trim().to_owned();
    let reason = parsed.reason?.trim().to_owned();
    if corrected.is_empty() || reason.is_empty() {
        return None;
    }

    let original = original.trim();
    let problematic_range = parsed
        .problematic_text
        .as_deref()
        .map(str::trim)
        .filter(|fragment| !fragment.is_empty())
        .and_then(|fragment| {
            let start = original.find(fragment)?;
            Some(start..start + fragment.len())
        });
    Some(ExpressionCorrection {
        original: original.to_owned(),
        problematic_range,
        corrected,
        reason,
    })
}
