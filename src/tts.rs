use futures_util::{SinkExt, StreamExt};
use reqwest::Url;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio_tungstenite::tungstenite::{
    Message, client::IntoClientRequest, http::header::AUTHORIZATION, protocol::WebSocketConfig,
};

const DASHSCOPE_WS_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_AUDIO_BYTES: usize = 32 * 1024 * 1024;
const CANCELLED: &str = "朗读已取消。";

pub fn synthesize(
    text: &str,
    base_url: &str,
    entered_key: Option<&str>,
    model: &str,
    voice: &str,
    rate: f32,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("朗读文本为空。".into());
    }
    if ![0.5_f32, 1.0, 1.5].contains(&rate) {
        return Err("发音速度选项无效。".into());
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }

    // Keep endpoint, provider defaults, and cache keys compatible with the legacy synthesizer.
    let (endpoint, dashscope) = speech_endpoint(base_url)?;
    let mut model = model.trim();
    let mut voice = voice.trim().to_owned();
    if dashscope {
        if model.is_empty() || model == "tts-1" {
            model = "qwen-audio-3.1-tts-flash";
        }
        if voice.is_empty() || voice == "alloy" {
            voice = "longanhuan_v3.1".into();
        }
    }
    if model.eq_ignore_ascii_case("FunAudioLLM/CosyVoice2-0.5B") && !voice.contains(':') {
        voice = format!("FunAudioLLM/CosyVoice2-0.5B:{voice}");
    }
    if model.is_empty() || voice.is_empty() {
        return Err("请填写 TTS 模型和音色 ID。".into());
    }

    let mut digest = Sha256::new();
    for field in [text, model, voice.as_str(), &format!("{rate:.1}")] {
        digest.update(field.as_bytes());
        digest.update(b"\0");
    }
    digest.update(endpoint.as_bytes());
    let cache_dir = crate::dictionary::tts_cache_dir();
    let cache_path = cache_dir.join(format!("{:x}.mp3", digest.finalize()));
    let cached_audio = read_cached_audio(&cache_path);
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    if let Some(audio) = cached_audio {
        return Ok(audio);
    }

    let stored_key;
    let api_key = match entered_key {
        Some(key) => key,
        None => {
            stored_key = crate::settings_store::read_tts_key()?.unwrap_or_default();
            &stored_key
        }
    }
    .trim();
    if api_key.is_empty() {
        return Err("TTS API Key 未配置。".into());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "无法初始化 TTS 后台任务。")?;
    let audio = runtime.block_on(async {
        // The GPUI worker owns the cancellation flag while this runtime handles I/O.
        // Dropping the selected request future closes the connection if speech is stopped.
        tokio::select! {
            biased;
            _ = wait_for_cancellation(cancelled) => Err(CANCELLED.into()),
            result = async {
                if dashscope {
                    dashscope_synthesize(&endpoint, api_key, model, &voice, rate, text).await
                } else {
                    http_synthesize(&endpoint, api_key, model, &voice, rate, text).await
                }
            } => result,
        }
    })?;
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    if !is_mp3(&audio) {
        return Err("TTS API 未返回可识别的 MP3 音频。".into());
    }
    // An unavailable cache must never prevent playback of the returned audio.
    if cache_is_writable(&cache_dir)
        && fs::create_dir_all(&cache_dir).is_ok()
        && let Ok(mut temporary) = tempfile::NamedTempFile::new_in(&cache_dir)
        && temporary.write_all(&audio).is_ok()
    {
        let _ = temporary.persist(&cache_path);
    }
    Ok(audio)
}

fn read_cached_audio(path: &Path) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    let file_size = metadata.len();
    if !metadata.is_file() || file_size > MAX_AUDIO_BYTES as u64 {
        return None;
    }
    let mut audio = Vec::new();
    audio.try_reserve_exact(file_size as usize + 1).ok()?;
    file.take(MAX_AUDIO_BYTES as u64 + 1)
        .read_to_end(&mut audio)
        .ok()?;
    (audio.len() <= MAX_AUDIO_BYTES && is_mp3(&audio)).then_some(audio)
}

fn cache_is_writable(directory: &Path) -> bool {
    let legacy_root = Path::new(r"D:\MiniTrans");
    let directory = if directory.is_absolute() {
        directory.to_path_buf()
    } else {
        let Ok(current_dir) = std::env::current_dir() else {
            return false;
        };
        current_dir.join(directory)
    };
    // Resolve the nearest existing parent, including junctions. The cache's tts/
    // directory may not exist yet, and creating it under the legacy project is forbidden.
    let Some(parent) = directory.ancestors().find(|ancestor| ancestor.exists()) else {
        return false;
    };
    let (Ok(resolved_parent), Ok(remaining)) =
        (parent.canonicalize(), directory.strip_prefix(parent))
    else {
        return false;
    };
    let mut resolved = resolved_parent;
    for component in remaining.components() {
        if component == std::path::Component::ParentDir {
            return false;
        }
        resolved.push(component);
    }
    let legacy_root = legacy_root
        .canonicalize()
        .unwrap_or_else(|_| legacy_root.to_path_buf());
    !case_insensitive_path(&resolved).starts_with(case_insensitive_path(&legacy_root))
}

fn case_insensitive_path(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

async fn wait_for_cancellation(cancelled: &AtomicBool) {
    while !cancelled.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn is_mp3(audio: &[u8]) -> bool {
    if audio.len() < 4 {
        return false;
    }
    if audio.starts_with(b"ID3") {
        return audio.len() > 10;
    }
    // A stream without an ID3 tag starts with its first MPEG audio frame.
    audio[0] == 0xff && audio[1] & 0xe0 == 0xe0 && audio[1] & 0x06 == 0x02
}

fn speech_endpoint(value: &str) -> Result<(String, bool), String> {
    let value = value.trim().trim_end_matches('/');
    let with_scheme;
    let base = if value.contains("://") {
        value
    } else {
        with_scheme = format!("https://{value}");
        &with_scheme
    };
    let mut url = Url::parse(base).map_err(|_| "TTS API Base URL 无效。")?;
    let host = url.host_str().ok_or("TTS API Base URL 缺少主机名。")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("TTS API Base URL 不能包含凭据、查询参数或片段。".into());
    }
    let normalized_host = host.trim_end_matches('.');
    let dashscope = normalized_host == "aliyuncs.com" || normalized_host.ends_with(".aliyuncs.com");
    if dashscope {
        if !matches!(url.scheme(), "https" | "http" | "wss" | "ws") {
            return Err("DashScope API Base URL 协议无效。".into());
        }
        let port = url
            .port()
            .map(|port| format!(":{port}"))
            .unwrap_or_default();
        return Ok((format!("wss://{host}{port}/api-ws/v1/inference"), true));
    }
    let is_loopback = matches!(normalized_host, "localhost" | "127.0.0.1" | "[::1]" | "::1");
    if url.scheme() != "https" && !(url.scheme() == "http" && is_loopback) {
        return Err("TTS Base URL 请使用 HTTPS；本机回环地址允许 HTTP。".into());
    }

    // The legacy config accepts either a base URL or the full speech endpoint.
    let path = url.path().trim_end_matches('/');
    let lower_path = path.to_ascii_lowercase();
    let speech_path = if lower_path.ends_with("/v1/audio/speech") {
        path.to_owned()
    } else {
        let path = if lower_path.ends_with("/audio/speech") {
            &path[..path.len() - "/audio/speech".len()]
        } else {
            path
        };
        let path = path.trim_end_matches('/');
        if path.ends_with("/v1") {
            format!("{path}/audio/speech")
        } else {
            format!("{path}/v1/audio/speech")
        }
    };
    url.set_path(&speech_path);
    Ok((url.to_string(), false))
}

async fn http_synthesize(
    endpoint: &str,
    api_key: &str,
    model: &str,
    voice: &str,
    rate: f32,
    text: &str,
) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法初始化 TTS API 连接。")?;
    let mut response = client
        .post(endpoint)
        .bearer_auth(api_key)
        .json(&json!({
            "model": model,
            "voice": voice,
            "input": text,
            "speed": rate,
            "response_format": "mp3"
        }))
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                "TTS API 连接超时。"
            } else {
                "TTS API 连接失败。"
            }
        })?;
    if !response.status().is_success() {
        return Err(format!(
            "TTS API 返回错误状态 {}。",
            response.status().as_u16()
        ));
    }
    let mut audio = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "TTS API 音频读取失败。")?
    {
        append_audio(&mut audio, &chunk)?;
    }
    Ok(audio)
}

fn append_audio(audio: &mut Vec<u8>, frame: &[u8]) -> Result<(), String> {
    if frame.len() > MAX_AUDIO_BYTES.saturating_sub(audio.len()) {
        return Err("TTS API 音频超过 32 MB。".into());
    }
    audio.extend_from_slice(frame);
    Ok(())
}

type DashScopeSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn dashscope_send_message(
    socket: &mut DashScopeSocket,
    message: Message,
) -> Result<(), String> {
    tokio::time::timeout(DASHSCOPE_WS_TIMEOUT, socket.send(message))
        .await
        .map_err(|_| "DashScope WebSocket 发送超时（15 秒）。")?
        .map_err(|_| "DashScope WebSocket 发送失败。".into())
}

async fn dashscope_send_event(socket: &mut DashScopeSocket, event: Value) -> Result<(), String> {
    dashscope_send_message(socket, Message::Text(event.to_string().into())).await
}

async fn dashscope_next_message(socket: &mut DashScopeSocket) -> Result<Message, String> {
    tokio::time::timeout(DASHSCOPE_WS_TIMEOUT, socket.next())
        .await
        .map_err(|_| "DashScope WebSocket 读取超时（15 秒）。")?
        .ok_or("DashScope WebSocket 已断开。")?
        .map_err(|_| "DashScope WebSocket 读取失败。".into())
}

fn dashscope_event(message: &str) -> Result<Value, String> {
    serde_json::from_str(message).map_err(|_| "DashScope WebSocket 返回无效 JSON。".into())
}

async fn dashscope_synthesize(
    url: &str,
    api_key: &str,
    model: &str,
    voice: &str,
    rate: f32,
    text: &str,
) -> Result<Vec<u8>, String> {
    let mut request = url
        .into_client_request()
        .map_err(|_| "DashScope WebSocket 请求无效。")?;
    let mut authorization: tokio_tungstenite::tungstenite::http::HeaderValue =
        format!("Bearer {api_key}")
            .parse()
            .map_err(|_| "DashScope TTS 密钥无法用于请求认证。")?;
    authorization.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, authorization);
    let socket_config = WebSocketConfig::default().max_message_size(Some(MAX_AUDIO_BYTES));
    let (mut socket, _) = tokio::time::timeout(
        DASHSCOPE_WS_TIMEOUT,
        tokio_tungstenite::connect_async_with_config(request, Some(socket_config), false),
    )
    .await
    .map_err(|_| "DashScope WebSocket 连接超时（15 秒）。")?
    .map_err(|error| match error {
        tokio_tungstenite::tungstenite::Error::Http(response) => {
            format!(
                "DashScope WebSocket 握手失败（HTTP {}）。",
                response.status().as_u16()
            )
        }
        _ => "DashScope WebSocket 连接失败。".into(),
    })?;

    let task_id = uuid::Uuid::new_v4().to_string();
    dashscope_send_event(
        &mut socket,
        json!({
            "header": { "action": "run-task", "task_id": task_id, "streaming": "duplex" },
            "payload": {
                "task_group": "audio",
                "task": "tts",
                "function": "SpeechSynthesizer",
                "model": model,
                "parameters": {
                    "text_type": "PlainText",
                    "voice": voice,
                    "format": "mp3",
                    "sample_rate": 22050,
                    "rate": rate
                },
                "input": {}
            }
        }),
    )
    .await?;

    loop {
        match dashscope_next_message(&mut socket).await? {
            Message::Text(message) => {
                let value = dashscope_event(message.as_ref())?;
                match value["header"]["event"].as_str() {
                    Some("task-failed") => {
                        return Err(
                            "DashScope 拒绝启动朗读任务，请检查凭据、模型和音色 ID。".into()
                        );
                    }
                    Some("task-started") => break,
                    _ => {}
                }
            }
            Message::Close(_) => return Err("DashScope 在 task-started 前关闭了连接。".into()),
            Message::Ping(payload) => {
                dashscope_send_message(&mut socket, Message::Pong(payload)).await?;
            }
            _ => {}
        }
    }

    dashscope_send_event(
        &mut socket,
        json!({
            "header": { "action": "continue-task", "task_id": task_id, "streaming": "duplex" },
            "payload": { "input": { "text": text } }
        }),
    )
    .await?;
    dashscope_send_event(
        &mut socket,
        json!({
            "header": { "action": "finish-task", "task_id": task_id, "streaming": "duplex" },
            "payload": { "input": {} }
        }),
    )
    .await?;

    let mut audio = Vec::new();
    loop {
        match dashscope_next_message(&mut socket).await? {
            Message::Binary(frame) => append_audio(&mut audio, &frame)?,
            Message::Text(message) => {
                let value = dashscope_event(message.as_ref())?;
                match value["header"]["event"].as_str() {
                    Some("task-failed") => {
                        return Err("DashScope 合成朗读失败，请检查文本、模型和音色 ID。".into());
                    }
                    Some("task-finished") => break,
                    _ => {}
                }
            }
            Message::Close(_) => return Err("DashScope 在 task-finished 前关闭了连接。".into()),
            Message::Ping(payload) => {
                dashscope_send_message(&mut socket, Message::Pong(payload)).await?;
            }
            _ => {}
        }
    }
    if audio.is_empty() {
        return Err("DashScope 合成结束，但没有返回音频帧。".into());
    }
    Ok(audio)
}
