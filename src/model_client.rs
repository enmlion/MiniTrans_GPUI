use serde_json::Value;
use std::io::Read;

const MAX_JSON_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SSE_EVENT_BYTES: usize = 1024 * 1024;

pub fn stream_translation(
    mode: &str,
    host: &str,
    path: &str,
    model: &str,
    reasoning_enabled: bool,
    system_prompt: &str,
    text: &str,
    api_key: &str,
    on_delta: impl FnMut(String),
) -> Result<(), String> {
    stream_translation_with_cancel(
        mode,
        host,
        path,
        model,
        reasoning_enabled,
        system_prompt,
        text,
        api_key,
        || Ok(()),
        on_delta,
    )
}

pub(crate) fn stream_translation_with_cancel(
    mode: &str,
    host: &str,
    path: &str,
    model: &str,
    reasoning_enabled: bool,
    system_prompt: &str,
    text: &str,
    api_key: &str,
    check_cancelled: impl Fn() -> Result<(), String>,
    mut on_delta: impl FnMut(String),
) -> Result<(), String> {
    check_cancelled()?;
    if text.trim().is_empty() {
        return Err("没有可翻译的文本。".into());
    }
    if api_key.trim().is_empty() {
        return Err("请先在设置中填写并保存 API 密钥。".into());
    }
    if mode == "youdao" {
        return Err("有道接口不支持流式 AI 讲解。".into());
    }

    let endpoint = build_translation_endpoint(mode, host, path, model)?;
    let prompt = if system_prompt.trim().is_empty() {
        "你是一名专业翻译与词典助手。请准确理解输入内容，给出简洁、自然的翻译，并在输入为单词时补充词性、音标、常见搭配与例句。请保留原文的段落结构和专业术语。"
    } else {
        system_prompt.trim()
    };
    let mut body = translation_request_body(mode, model, prompt, text)?;
    let supports_reasoning = mode == "openai-chat"
        && ["deepseek-v4", "deepseek-v3", "qwen3"]
            .iter()
            .any(|marker| model.to_ascii_lowercase().contains(marker));
    if supports_reasoning {
        body["enable_thinking"] = serde_json::json!(reasoning_enabled);
    }

    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法初始化翻译服务连接。".to_string())?;
    let mut request = client
        .post(endpoint)
        .timeout(std::time::Duration::from_secs(60))
        .header("accept", "text/event-stream")
        .json(&body);
    request = match mode {
        "openai-chat" | "openai-responses" => request.bearer_auth(api_key.trim()),
        "claude" => request
            .header("x-api-key", api_key.trim())
            .header("anthropic-version", "2023-06-01"),
        "gemini" => request.header("x-goog-api-key", api_key.trim()),
        _ => return Err("当前 API 模式暂不支持流式翻译。".into()),
    };

    check_cancelled()?;
    let response = request.send();
    check_cancelled()?;
    let mut response = response.map_err(|error| {
        if error.is_timeout() {
            "翻译服务响应超时，请重试。".to_string()
        } else {
            "无法连接翻译服务，请检查接口与网络。".to_string()
        }
    })?;
    if !response.status().is_success() {
        return Err(format!(
            "翻译服务返回 HTTP {}。请检查接口、模型、密钥和服务权限。",
            response.status().as_u16()
        ));
    }
    if !response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
        })
    {
        return Err(
            "接口未返回 SSE 流，请检查 API 模式和路径（Gemini 路径须包含 alt=sse）。".into(),
        );
    }

    let mut parser = TranslationSse::default();
    let mut total_bytes = 0usize;
    let mut received_text = false;
    let mut completed = false;
    let mut consume = |data: &str| -> Result<bool, String> {
        check_cancelled()?;
        let (delta, done) = decode_translation_event(mode, data)?;
        if !delta.is_empty() {
            total_bytes = total_bytes.saturating_add(delta.len());
            if total_bytes > 512 * 1024 {
                return Err("译文超出大小限制。".into());
            }
            received_text = true;
            on_delta(delta);
        }
        Ok(done)
    };

    let mut buffer = [0u8; 8192];
    loop {
        check_cancelled()?;
        let bytes_read = response.read(&mut buffer);
        check_cancelled()?;
        let bytes_read = bytes_read.map_err(|error| {
            if error.kind() == std::io::ErrorKind::TimedOut {
                "接收译文超时，请重试。".to_string()
            } else {
                "接收译文时连接中断，请重试。".to_string()
            }
        })?;
        if bytes_read == 0 {
            break;
        }
        if parser.read(&buffer[..bytes_read], &mut consume)? {
            completed = true;
            break;
        }
    }
    if !completed {
        completed = parser.read(b"\n\n", &mut consume)?;
    }
    if !completed {
        return Err("翻译流提前结束，译文可能不完整。".into());
    }
    if !received_text {
        return Err("翻译服务未返回文本。".into());
    }
    Ok(())
}

fn build_translation_endpoint(
    mode: &str,
    host: &str,
    path: &str,
    model: &str,
) -> Result<reqwest::Url, String> {
    if !matches!(
        mode,
        "openai-chat" | "openai-responses" | "claude" | "gemini"
    ) {
        return Err("当前 API 模式暂不支持流式翻译。".into());
    }
    let host = host.trim().trim_end_matches('/');
    let path = path.trim();
    if host.is_empty() || path.is_empty() || model.trim().is_empty() {
        return Err("请填写完整的 API 主机、路径和模型名称。".into());
    }
    let resolved_path = if mode == "gemini" {
        path.replace("{model}", model.trim())
            .replace(":generateContent", ":streamGenerateContent")
    } else {
        path.to_owned()
    };
    let endpoint_text = if resolved_path.starts_with('/') {
        format!("{host}{resolved_path}")
    } else {
        format!("{host}/{resolved_path}")
    };
    let mut endpoint =
        reqwest::Url::parse(&endpoint_text).map_err(|_| "API 主机或路径格式无效。".to_string())?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.fragment().is_some()
        || (mode != "gemini" && endpoint.query().is_some())
    {
        return Err(
            "API 地址必须使用 HTTP 或 HTTPS，且不能包含账号、密码、查询参数或片段。".into(),
        );
    }
    if mode == "gemini" {
        if !endpoint.path().contains(":streamGenerateContent") {
            endpoint.set_path(&format!(
                "{}:streamGenerateContent",
                endpoint.path().trim_end_matches('/')
            ));
        }
        if endpoint.query().is_none() {
            endpoint.set_query(Some("alt=sse"));
        }
    }
    Ok(endpoint)
}

fn translation_request_body(
    mode: &str,
    model: &str,
    prompt: &str,
    text: &str,
) -> Result<Value, String> {
    let messages = serde_json::json!([
        {"role": "system", "content": prompt},
        {"role": "user", "content": text}
    ]);
    match mode {
        "openai-chat" => {
            Ok(serde_json::json!({"model": model.trim(), "messages": messages, "stream": true}))
        }
        "openai-responses" => Ok(
            serde_json::json!({"model": model.trim(), "instructions": prompt, "input": text, "stream": true}),
        ),
        "claude" => Ok(
            serde_json::json!({"model": model.trim(), "system": prompt, "messages": [{"role": "user", "content": text}], "max_tokens": 4096, "stream": true}),
        ),
        "gemini" => Ok(
            serde_json::json!({"systemInstruction": {"parts": [{"text": prompt}]}, "contents": [{"role": "user", "parts": [{"text": text}]}]}),
        ),
        _ => Err("当前 API 模式暂不支持流式翻译。".into()),
    }
}

fn decode_translation_event(mode: &str, data: &str) -> Result<(String, bool), String> {
    if data.trim() == "[DONE]" {
        return Ok((String::new(), true));
    }
    let value: Value = serde_json::from_str(data)
        .map_err(|_| "无法解析流式响应，请检查 API 模式与路径是否匹配。".to_string())?;
    let kind = value["type"].as_str().unwrap_or_default();
    if value.get("error").is_some_and(|error| !error.is_null())
        || matches!(kind, "error" | "response.failed" | "response.incomplete")
    {
        return Err("翻译服务返回流式错误或未完成译文。".into());
    }
    let (text, done) = match mode {
        "openai-chat" => {
            let choice = &value["choices"][0];
            if matches!(
                choice["finish_reason"].as_str(),
                Some("length" | "content_filter")
            ) {
                return Err("翻译服务截断或拦截了译文。".into());
            }
            (
                choice["delta"]["content"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                choice["finish_reason"].as_str() == Some("stop"),
            )
        }
        "openai-responses" => (
            if kind == "response.output_text.delta" {
                value["delta"].as_str().unwrap_or_default().to_owned()
            } else {
                String::new()
            },
            kind == "response.completed",
        ),
        "claude" => {
            if kind == "message_delta"
                && matches!(
                    value["delta"]["stop_reason"].as_str(),
                    Some("max_tokens" | "refusal")
                )
            {
                return Err("Claude 截断或拦截了译文。".into());
            }
            let part = if kind == "content_block_start" {
                &value["content_block"]
            } else if kind == "content_block_delta" {
                &value["delta"]
            } else {
                &Value::Null
            };
            (
                if matches!(part["type"].as_str(), Some("text" | "text_delta")) {
                    part["text"].as_str().unwrap_or_default().to_owned()
                } else {
                    String::new()
                },
                kind == "message_stop",
            )
        }
        "gemini" => {
            let candidate = &value["candidates"][0];
            if value["promptFeedback"]["blockReason"].is_string()
                || candidate["finishReason"]
                    .as_str()
                    .is_some_and(|reason| reason != "STOP" && reason != "FINISH_REASON_UNSPECIFIED")
            {
                return Err("Gemini 截断或拦截了译文。".into());
            }
            let text = candidate["content"]["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|part| part["thought"].as_bool() != Some(true))
                .filter_map(|part| part["text"].as_str())
                .collect();
            (text, candidate["finishReason"].as_str() == Some("STOP"))
        }
        _ => return Err("当前 API 模式暂不支持流式翻译。".into()),
    };
    Ok((text, done))
}

#[derive(Default)]
struct TranslationSse {
    line: Vec<u8>,
    data: String,
    skip_lf: bool,
    seen_first_line: bool,
}

impl TranslationSse {
    fn read(
        &mut self,
        mut bytes: &[u8],
        mut emit: impl FnMut(&str) -> Result<bool, String>,
    ) -> Result<bool, String> {
        while !bytes.is_empty() {
            if self.skip_lf {
                self.skip_lf = false;
                bytes = bytes.strip_prefix(b"\n").unwrap_or(bytes);
                if bytes.is_empty() {
                    break;
                }
            }
            let line_end = bytes.iter().position(|&byte| matches!(byte, b'\r' | b'\n'));
            let part = &bytes[..line_end.unwrap_or(bytes.len())];
            if self.line.len() + self.data.len() + part.len() > MAX_SSE_EVENT_BYTES {
                return Err("流式响应事件过大。".into());
            }
            self.line.extend_from_slice(part);
            let Some(line_end) = line_end else {
                break;
            };
            self.skip_lf = bytes[line_end] == b'\r';
            bytes = &bytes[line_end + 1..];

            let mut line = std::str::from_utf8(&self.line)
                .map_err(|_| "流式响应不是有效的 UTF-8。".to_string())?;
            if !self.seen_first_line {
                self.seen_first_line = true;
                line = line.strip_prefix('\u{feff}').unwrap_or(line);
            }
            if line.is_empty() && !self.data.is_empty() {
                let data = self.data.strip_suffix('\n').unwrap_or(&self.data);
                let done = !data.is_empty() && emit(data)?;
                self.data.clear();
                if done {
                    self.line.clear();
                    return Ok(true);
                }
            } else if let Some(data) = line
                .strip_prefix("data:")
                .or_else(|| (line == "data").then_some(""))
            {
                self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
                self.data.push('\n');
            }
            self.line.clear();
        }
        Ok(false)
    }
}

pub fn fetch_models(
    mode: &str,
    host: &str,
    path: &str,
    api_key: &str,
) -> Result<Vec<String>, String> {
    if mode == "youdao" {
        return Err("有道翻译使用应用 ID 和应用密钥，不提供模型列表接口。".into());
    }
    if api_key.trim().is_empty() {
        return Err("请先填写或保存 API 密钥。".into());
    }

    let endpoint = build_models_endpoint(mode, host, path)?;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法初始化模型列表连接。".to_string())?;
    let mut request = client
        .get(endpoint)
        .timeout(std::time::Duration::from_secs(20))
        .header("accept", "application/json");
    request = match mode {
        "openai-chat" | "openai-responses" => request.bearer_auth(api_key.trim()),
        "claude" => request
            .header("x-api-key", api_key.trim())
            .header("anthropic-version", "2023-06-01"),
        "gemini" => request.header("x-goog-api-key", api_key.trim()),
        _ => return Err("当前 API 模式暂不支持获取模型列表。".into()),
    };

    let response = request.send().map_err(|error| {
        if error.is_timeout() {
            "获取模型列表超时。".to_string()
        } else {
            "无法连接模型列表接口，请检查 API 主机和网络。".to_string()
        }
    })?;
    if !response.status().is_success() {
        return Err(format!(
            "模型列表接口返回 HTTP {}。",
            response.status().as_u16()
        ));
    }

    let body = read_bounded_json(
        response,
        "模型列表响应过大。",
        "模型列表响应不是有效 JSON。",
    )?;
    let models = if mode == "gemini" {
        parse_gemini_models(&body)
    } else {
        parse_openai_style_models(&body)?
    };
    if models.len() > 2000 {
        return Err("模型列表项目过多，已拒绝加载。".into());
    }
    if models.is_empty() {
        return Err("接口没有返回可用模型。".into());
    }
    Ok(models)
}

pub(crate) fn read_bounded_json(
    response: reqwest::blocking::Response,
    too_large: &str,
    invalid_body: &str,
) -> Result<Value, String> {
    if response
        .content_length()
        .is_some_and(|size| size > MAX_JSON_RESPONSE_BYTES)
    {
        return Err(too_large.into());
    }
    let mut body = Vec::new();
    response
        .take(MAX_JSON_RESPONSE_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|_| invalid_body.to_string())?;
    if body.len() as u64 > MAX_JSON_RESPONSE_BYTES {
        return Err(too_large.into());
    }
    serde_json::from_slice(&body).map_err(|_| invalid_body.to_string())
}

fn build_models_endpoint(mode: &str, host: &str, path: &str) -> Result<reqwest::Url, String> {
    if !matches!(
        mode,
        "openai-chat" | "openai-responses" | "claude" | "gemini"
    ) {
        return Err("当前 API 模式暂不支持获取模型列表。".into());
    }
    let host = host.trim().trim_end_matches('/');
    let path = path.trim();
    if host.is_empty() || path.is_empty() {
        return Err("请填写完整的 API 主机和路径。".into());
    }
    let endpoint_text = if path.starts_with('/') {
        format!("{host}{path}")
    } else {
        format!("{host}/{path}")
    };
    let mut endpoint =
        reqwest::Url::parse(&endpoint_text).map_err(|_| "API 主机或路径格式无效。".to_string())?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(
            "API 地址必须使用 HTTP 或 HTTPS，且不能包含账号、密码、查询参数或片段。".into(),
        );
    }

    let endpoint_path = endpoint.path().trim_end_matches('/');
    let base = match mode {
        "openai-chat" => endpoint_path.strip_suffix("/chat/completions"),
        "openai-responses" => endpoint_path.strip_suffix("/responses"),
        "claude" => endpoint_path.strip_suffix("/messages"),
        "gemini" => endpoint_path
            .split("/models/")
            .next()
            .filter(|base| *base != endpoint_path),
        _ => None,
    }
    .ok_or_else(|| "请填写与当前 API 模式匹配的完整 API 路径。".to_string())?;
    endpoint.set_path(&format!("{}/models", base.trim_end_matches('/')));
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    Ok(endpoint)
}

fn parse_openai_style_models(body: &Value) -> Result<Vec<String>, String> {
    let entries = body["data"]
        .as_array()
        .or_else(|| body["models"].as_array())
        .ok_or_else(|| "模型列表响应缺少 data 或 models 数组。".to_string())?;
    Ok(entries
        .iter()
        .filter_map(|model| model["id"].as_str().or_else(|| model["name"].as_str()))
        .map(str::to_string)
        .collect())
}

fn parse_gemini_models(body: &Value) -> Vec<String> {
    body["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| {
            model["supportedGenerationMethods"]
                .as_array()
                .is_none_or(|methods| {
                    methods
                        .iter()
                        .any(|method| method.as_str() == Some("streamGenerateContent"))
                })
        })
        .filter_map(|model| model["name"].as_str())
        .map(|name| name.strip_prefix("models/").unwrap_or(name).to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{MAX_SSE_EVENT_BYTES, TranslationSse};

    #[test]
    fn sse_accepts_a_bom_and_mixed_line_endings_across_chunks() {
        let mut parser = TranslationSse::default();
        let mut events = Vec::new();
        let input = "\u{feff}: ping\r\ndata:\r\n\r\ndata: 你好\rdata: 世界\n\r\ndata: [DONE]\r\r";
        let completed = input.as_bytes().chunks(1).any(|chunk| {
            parser
                .read(chunk, |data| {
                    events.push(data.to_owned());
                    Ok(data == "[DONE]")
                })
                .unwrap()
        });
        assert!(completed);
        assert_eq!(events, ["你好\n世界", "[DONE]"]);
    }

    #[test]
    fn sse_rejects_an_oversized_unterminated_line() {
        let mut parser = TranslationSse::default();
        let partial_line = vec![b'a'; MAX_SSE_EVENT_BYTES];
        assert!(!parser.read(&partial_line, |_| Ok(false)).unwrap());
        assert!(parser.read(b"a", |_| Ok(false)).is_err());
    }
}
