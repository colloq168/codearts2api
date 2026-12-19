//! Trae 适配器。
//!
//! Trae 的数据面是自研协议：`POST {core}/api/ide/v1/llm_raw_chat`，请求体是
//! `{model_name, messages:[{role, content:[parts]}], stream:true, ...}`，响应恒定
//! 为 SSE，事件名不是 OpenAI 的 delta，而是
//! `metadata / output / token_usage / done / error`。适配层把它翻译成 OpenAI
//! `chat.completion.chunk`。协议事实源：`trae2api-hub/trae_client.py`。
//!
//! 双区：`site=cn`（国内版）用 `Cloud-IDE-JWT` 鉴权与 `Trae CN/3.4.3` UA；
//! `site=intl`（国际版）用 `Bearer` + 当前客户端版本头（否则 4015 风控）。

use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};

use super::common;
use super::{AccountContext, ProvFuture, ProviderAdapter, ProviderError};
use crate::chat::{ApiError, EventStream, StreamEvent};
use crate::models::ModelInfo;

pub struct TraeAdapter;

const APP_ID: &str = "6eefa01c-1036-4c7e-9ca5-d891f63bfcd8";
const PLUGIN_CHANNEL: &str = "icube-ai";
const CN_VERSION_CODE: &str = "20260212";
const PATH_CHAT: &str = "/api/ide/v1/llm_raw_chat";
const PATH_MODEL_LIST: &str = "/api/ide/v1/model_list";

/// 列表拉取失败时的兜底（仅收客户端可见模型）。
const CN_STATIC_MODELS: &[&str] = &[
    "Doubao-Seed-2.1-Pro",
    "glm-5.3",
    "glm-5.3-flash",
    "deepseek-v4.1-flash",
    "kimi-k3.1-pro",
    "minimax-m3.1-flash",
    "qwen3.8-max",
];

fn realm(ctx: &AccountContext) -> &'static str {
    match ctx.opt("site").unwrap_or("cn") {
        "intl" | "global" | "international" | "us" => "intl",
        _ => "cn",
    }
}

fn core(ctx: &AccountContext) -> String {
    if let Some(base) = ctx.opt("base") {
        return base.trim_end_matches('/').to_string();
    }
    if realm(ctx) == "intl" {
        "https://core-normal.traeapi.us".to_string()
    } else {
        "https://trae-api-cn.mchost.guru".to_string()
    }
}

fn req_id() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// 稳定派生的「虚拟设备」ID：同账号长期不变（上游按设备认人）。
fn device_id(ctx: &AccountContext) -> String {
    if let Some(d) = ctx.opt("device_id") {
        return d.to_string();
    }
    stable_hex(ctx.account.id.as_bytes(), "device")
}

fn machine_id(ctx: &AccountContext) -> String {
    if let Some(m) = ctx.opt("machine_id") {
        return m.to_string();
    }
    stable_hex(ctx.account.id.as_bytes(), "machine")
}

fn stable_hex(seed: &[u8], salt: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(salt.as_bytes());
    h.update(seed);
    hex::encode(&h.finalize()[..16])
}

fn auth_headers(ctx: &AccountContext) -> Vec<(String, String)> {
    let token = ctx.token();
    let r = realm(ctx);
    let mut h: Vec<(String, String)> = Vec::new();
    if r == "intl" {
        h.push(("Authorization".into(), format!("Bearer {token}")));
        h.push(("x-ide-token".into(), token.to_string()));
        h.push(("x-ide-version-code".into(), "20260924".into()));
        h.push(("x-ide-version".into(), "3.6.2".into()));
        h.push(("x-app-version".into(), "3.6.2".into()));
        h.push(("x-app-version-code".into(), "20260924".into()));
        h.push(("store-country-code".into(), "us".into()));
        h.push(("User-Agent".into(), "TraeClient/TTNet".into()));
    } else {
        h.push(("Authorization".into(), format!("Cloud-IDE-JWT {token}")));
        h.push(("x-ide-token".into(), token.to_string()));
        h.push(("x-ide-version-code".into(), CN_VERSION_CODE.into()));
        h.push(("User-Agent".into(), "Trae CN/3.4.3".into()));
    }
    h.push(("X-App-Id".into(), APP_ID.into()));
    h.push(("x-plugin-channel".into(), PLUGIN_CHANNEL.into()));
    h.push(("X-Device-Id".into(), device_id(ctx)));
    h.push(("X-Machine-Id".into(), machine_id(ctx)));
    h.push(("X-Request-Id".into(), req_id()));
    h
}

fn text_part(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

fn normalize_content(content: Option<&Value>) -> Value {
    match content {
        None => json!([text_part("")]),
        Some(Value::String(s)) => json!([text_part(s)]),
        Some(Value::Array(items)) => {
            let mut parts = Vec::new();
            for it in items {
                match it {
                    Value::String(s) => parts.push(text_part(s)),
                    Value::Object(_) => {
                        if it.get("type").and_then(|t| t.as_str()) == Some("text") {
                            parts.push(text_part(
                                it.get("text").and_then(|t| t.as_str()).unwrap_or(""),
                            ));
                        } else {
                            // 图片等非文本 part 原样透传（是否可读由账号/模型定）
                            parts.push(it.clone());
                        }
                    }
                    _ => {}
                }
            }
            if parts.is_empty() {
                json!([text_part("")])
            } else {
                Value::Array(parts)
            }
        }
        Some(Value::Object(_)) => json!([text_part(
            content
                .and_then(|c| c.get("text"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
        )]),
        Some(other) => json!([text_part(&other.to_string())]),
    }
}

fn build_chat_body(body: &Value, model: &str) -> Value {
    let messages = body
        .get("messages")
        .and_then(|m| m.as_array())
        .map(|arr| {
            arr.iter()
                .map(|m| {
                    let role = match m.get("role").and_then(|r| r.as_str()).unwrap_or("user") {
                        "assistant" => "assistant",
                        "system" => "system",
                        "tool" => "user", // Trae 无 tool 角色，工具结果并入 user
                        _ => "user",
                    };
                    let mut out = json!({
                        "role": role,
                        "content": normalize_content(m.get("content")),
                    });
                    if let Some(tc) = m.get("tool_calls") {
                        if !tc.is_null() {
                            out["tool_calls"] = tc.clone();
                        }
                    }
                    out
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let mut out = json!({
        "model_name": model,
        "messages": messages,
        "stream": true,
    });
    // 白名单参数透传（其余字段上游不认会 4001）
    for key in [
        "temperature",
        "top_p",
        "max_tokens",
        "stop",
        "presence_penalty",
        "frequency_penalty",
        "tools",
        "tool_choice",
    ] {
        if let Some(v) = body.get(key) {
            if !v.is_null() {
                out[key] = v.clone();
            }
        }
    }
    out
}

/// Trae SSE：`event: <name>\ndata: <json>`。逐帧产出 (event, Value)。
struct TraeSse<S, E> {
    bytes: S,
    buffer: Vec<u8>,
    _marker: std::marker::PhantomData<E>,
}

impl<S, E> TraeSse<S, E>
where
    S: Stream<Item = Result<bytes::Bytes, E>> + Unpin,
{
    fn new(bytes: S) -> Self {
        Self {
            bytes,
            buffer: Vec::new(),
            _marker: std::marker::PhantomData,
        }
    }

    /// 从缓冲区切出下一个完整行事件。返回 Some((event, data)) 或 None（需要更多字节）。
    fn drain_event(&mut self) -> Option<(String, String)> {
        let mut event_name: Option<String> = None;
        let mut data: Vec<String> = Vec::new();
        loop {
            let pos = self.buffer.iter().position(|b| *b == b'\n')?;
            let line: Vec<u8> = self.buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line[..line.len() - 1])
                .trim_end_matches('\r')
                .to_string();
            if line.is_empty() {
                // 一帧结束
                if data.is_empty() && event_name.is_none() {
                    continue;
                }
                let ev = event_name.take().unwrap_or_else(|| "message".to_string());
                let d = data.join("\n");
                return Some((ev, d));
            }
            if let Some(rest) = line.strip_prefix("event:") {
                event_name = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("data:") {
                data.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            }
        }
    }
}

fn map_trae_event(event: &str, data: &Value, model: &str, id: &str) -> Vec<Value> {
    match event {
        "output" => {
            let mut out = Vec::new();
            if let Some(text) = data.get("response").and_then(|v| v.as_str()) {
                if !text.is_empty() {
                    out.push(common::content_chunk(id, model, text));
                }
            }
            if let Some(reasoning) = data.get("reasoning_content").and_then(|v| v.as_str()) {
                if !reasoning.is_empty() {
                    out.push(common::reasoning_chunk(id, model, reasoning));
                }
            }
            if let Some(calls) = data.get("tool_calls").and_then(|c| c.as_array()) {
                let mut norm = Vec::new();
                for (i, call) in calls.iter().enumerate() {
                    let mut c = call.clone();
                    if c.get("index").is_none() {
                        c["index"] = json!(i);
                    }
                    norm.push(c);
                }
                if !norm.is_empty() {
                    out.push(common::make_chunk(
                        id,
                        model,
                        json!({"tool_calls": norm}),
                        None,
                    ));
                }
            }
            out
        }
        "token_usage" => vec![common::usage_chunk(
            id,
            model,
            common::normalize_usage(data, true),
        )],
        _ => Vec::new(),
    }
}

fn classify_error(data: &Value) -> ApiError {
    let code = data
        .get("code")
        .map(|c| {
            c.as_str()
                .map(|s| s.to_string())
                .unwrap_or_else(|| c.to_string())
        })
        .unwrap_or_else(|| "upstream_error".to_string());
    let msg = data
        .get("message")
        .or_else(|| data.get("error"))
        .and_then(|m| m.as_str())
        .unwrap_or("Trae 上游错误")
        .to_string();
    // 风控/鉴权/参数分类
    let status = match code.as_str() {
        "4015" | "4019" => axum::http::StatusCode::FORBIDDEN,
        "1001" => axum::http::StatusCode::UNAUTHORIZED,
        "4001" | "4023" => axum::http::StatusCode::BAD_REQUEST,
        _ => axum::http::StatusCode::BAD_GATEWAY,
    };
    ApiError::new(status, code, msg)
}

fn trae_stream<S, E>(bytes: S, model: String) -> EventStream
where
    S: Stream<Item = Result<bytes::Bytes, E>> + Send + 'static,
    E: std::error::Error + Send + 'static,
{
    Box::pin(async_stream::stream! {
        let id = common::chatcmpl_id();
        let mut sse = TraeSse::new(Box::pin(bytes));
        let mut finish: Option<String> = None;
        let mut ticker = tokio::time::interval(common::KEEPALIVE);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;
        let mut idle = Box::pin(tokio::time::sleep(common::IDLE_READ_TIMEOUT));
        let mut pending_usage: Option<Value> = None;

        loop {
            // 先尝试从缓冲切出完整事件
            while let Some((ev, d)) = sse.drain_event() {
                idle.as_mut().reset(tokio::time::Instant::now() + common::IDLE_READ_TIMEOUT);
                if d.trim() == "[DONE]" {
                    if let Some(u) = pending_usage.take() { yield Ok(StreamEvent::Chunk(u)); }
                    let fr = finish.clone().unwrap_or_else(|| "stop".to_string());
                    yield Ok(StreamEvent::Chunk(common::make_chunk(&id, &model, json!({}), Some(&fr))));
                    yield Ok(StreamEvent::Done);
                    return;
                }
                let Ok(value) = serde_json::from_str::<Value>(&d) else { continue };
                match ev.as_str() {
                    "error" => { yield Err(classify_error(&value)); return; }
                    "done" => {
                        finish = value
                            .get("finish_reason")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                            .or(Some("stop".to_string()));
                    }
                    "token_usage" => {
                        for chunk in map_trae_event("token_usage", &value, &model, &id) {
                            pending_usage = Some(chunk);
                        }
                    }
                    "output" => {
                        for chunk in map_trae_event("output", &value, &model, &id) {
                            yield Ok(StreamEvent::Chunk(chunk));
                        }
                    }
                    _ => {}
                }
            }

            tokio::select! {
                chunk = sse.bytes.next() => {
                    idle.as_mut().reset(tokio::time::Instant::now() + common::IDLE_READ_TIMEOUT);
                    match chunk {
                        Some(Ok(b)) => sse.buffer.extend_from_slice(&b),
                        Some(Err(e)) => {
                            yield Err(ApiError::new(
                                axum::http::StatusCode::BAD_GATEWAY,
                                "upstream_network_error",
                                format!("读取 Trae 流失败: {e}"),
                            ));
                            return;
                        }
                        None => {
                            // 连接结束：把残留缓冲当最后一帧
                            while let Some((ev, d)) = sse.drain_event() {
                                if let Ok(value) = serde_json::from_str::<Value>(&d) {
                                    if ev == "output" {
                                        for chunk in map_trae_event("output", &value, &model, &id) {
                                            yield Ok(StreamEvent::Chunk(chunk));
                                        }
                                    }
                                }
                            }
                            if let Some(u) = pending_usage.take() { yield Ok(StreamEvent::Chunk(u)); }
                            let fr = finish.clone().unwrap_or_else(|| "stop".to_string());
                            yield Ok(StreamEvent::Chunk(common::make_chunk(&id, &model, json!({}), Some(&fr))));
                            yield Ok(StreamEvent::Done);
                            return;
                        }
                    }
                }
                _ = idle.as_mut() => {
                    yield Err(ApiError::new(
                        axum::http::StatusCode::GATEWAY_TIMEOUT,
                        "upstream_idle_timeout",
                        "Trae 流长时间无数据",
                    ));
                    return;
                }
                _ = ticker.tick() => yield Ok(StreamEvent::Chunk(Value::Null)),
            }
        }
    })
}

fn parse_models(value: &Value) -> Vec<ModelInfo> {
    let rows = value
        .get("models")
        .and_then(|m| m.as_array())
        .or_else(|| {
            value
                .get("data")
                .and_then(|d| d.get("models"))
                .and_then(|m| m.as_array())
        })
        .or_else(|| value.get("data").and_then(|d| d.as_array()))
        .or_else(|| value.get("model_list").and_then(|m| m.as_array()))
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for row in rows {
        let id = row
            .get("name")
            .or_else(|| row.get("model_name"))
            .or_else(|| row.get("id"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let Some(id) = id else { continue };
        if id.is_empty() || out.iter().any(|m: &ModelInfo| m.id == id) {
            continue;
        }
        let mut info = ModelInfo::new(id.clone(), "trae");
        info.name = Some(id.clone());
        info.supports_images = true; // Trae 主流模型支持图片
        out.push(info);
    }
    out
}

fn static_models() -> Vec<ModelInfo> {
    CN_STATIC_MODELS
        .iter()
        .map(|id| {
            let mut info = ModelInfo::new(id.to_string(), "trae");
            info.supports_images = true;
            info
        })
        .collect()
}

impl ProviderAdapter for TraeAdapter {
    fn list_models<'a>(&'a self, ctx: AccountContext<'a>) -> ProvFuture<'a, Vec<ModelInfo>> {
        Box::pin(async move {
            if ctx.token().is_empty() {
                return Err(ProviderError::client(
                    axum::http::StatusCode::UNAUTHORIZED,
                    "missing_token",
                    "Trae 账号缺少 access token",
                ));
            }
            let url = format!("{}{PATH_MODEL_LIST}", core(&ctx));
            let headers = auth_headers(&ctx);
            let mut req = ctx
                .http
                .post(&url)
                .json(&json!({"function": "chat_v3"}))
                .timeout(std::time::Duration::from_secs(20));
            for (k, v) in &headers {
                req = req.header(k, v);
            }
            match req.send().await {
                Ok(resp) if resp.status().is_success() => {
                    let value: Value = resp.json().await.unwrap_or(Value::Null);
                    let models = parse_models(&value);
                    if models.is_empty() {
                        Ok(static_models())
                    } else {
                        Ok(models)
                    }
                }
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    eprintln!(
                        "[trae] 模型目录 HTTP {status}: {}（回退静态表）",
                        text.chars().take(200).collect::<String>()
                    );
                    Ok(static_models())
                }
                Err(e) => {
                    eprintln!("[trae] 模型目录请求失败: {e}（回退静态表）");
                    Ok(static_models())
                }
            }
        })
    }

    fn stream_chat<'a>(
        &'a self,
        ctx: AccountContext<'a>,
        model: String,
        body: Value,
        _client_stream: bool,
    ) -> ProvFuture<'a, EventStream> {
        Box::pin(async move {
            if ctx.token().is_empty() {
                return Err(ProviderError::client(
                    axum::http::StatusCode::UNAUTHORIZED,
                    "missing_token",
                    "Trae 账号缺少 access token",
                ));
            }
            let url = format!("{}{PATH_CHAT}", core(&ctx));
            let prepared = build_chat_body(&body, &model);
            let payload = serde_json::to_vec(&prepared).map_err(|e| {
                ProviderError::client(
                    axum::http::StatusCode::BAD_REQUEST,
                    "serialize_error",
                    format!("序列化 Trae 请求失败: {e}"),
                )
            })?;
            let mut req = ctx
                .http
                .post(&url)
                .body(payload)
                .header("Accept", "text/event-stream")
                .header("Cache-Control", "no-cache")
                .header("Content-Type", "application/json");
            for (k, v) in &auth_headers(&ctx) {
                req = req.header(k, v);
            }
            let resp = req.send().await.map_err(|e| {
                ProviderError::new(
                    axum::http::StatusCode::BAD_GATEWAY,
                    "upstream_network_error",
                    format!("Trae 请求失败: {e}"),
                )
            })?;
            let status = resp.status();
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(ProviderError::new(
                    axum::http::StatusCode::from_u16(status.as_u16())
                        .unwrap_or(axum::http::StatusCode::BAD_GATEWAY),
                    format!("upstream_{}", status.as_u16()),
                    format!(
                        "Trae HTTP {status}: {}",
                        text.chars().take(400).collect::<String>()
                    ),
                ));
            }
            Ok(trae_stream(resp.bytes_stream(), model))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_parts_body() {
        let body = json!({
            "messages": [
                {"role": "system", "content": "sys"},
                {"role": "user", "content": "hello"}
            ],
            "temperature": 0.5,
            "unsupported_field": 1
        });
        let out = build_chat_body(&body, "deepseek-v4.1-flash");
        assert_eq!(out["model_name"], "deepseek-v4.1-flash");
        assert_eq!(out["messages"][1]["content"][0]["type"], "text");
        assert_eq!(out["messages"][1]["content"][0]["text"], "hello");
        assert_eq!(out["temperature"], 0.5);
        assert!(out.get("unsupported_field").is_none());
        assert_eq!(out["stream"], true);
    }

    #[test]
    fn maps_output_event() {
        let id = "chatcmpl-test";
        let data = json!({"response": "hi", "reasoning_content": "think"});
        let chunks = map_trae_event("output", &data, "m", id);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0]["choices"][0]["delta"]["content"], "hi");
        assert_eq!(
            chunks[1]["choices"][0]["delta"]["reasoning_content"],
            "think"
        );
    }

    #[test]
    fn parses_static_when_empty() {
        assert!(!static_models().is_empty());
    }

    #[tokio::test]
    async fn trae_stream_translates_named_events() {
        use futures_util::StreamExt;
        let raw = concat!(
            "event: metadata\ndata: {\"chat_id\":\"c1\"}\n\n",
            "event: output\ndata: {\"response\":\"你好\"}\n\n",
            "event: output\ndata: {\"reasoning_content\":\"思考\"}\n\n",
            "event: token_usage\ndata: {\"prompt_tokens\":4,\"completion_tokens\":3,\"total_tokens\":7}\n\n",
            "event: done\ndata: {\"finish_reason\":\"stop\"}\n\n",
        );
        let bytes_stream = futures_util::stream::iter(vec![Ok::<bytes::Bytes, std::io::Error>(
            bytes::Bytes::from_static(raw.as_bytes()),
        )]);
        let mut stream = trae_stream(bytes_stream, "deepseek-v4.1-flash".to_string());
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut usage: Option<serde_json::Value> = None;
        let mut finish: Option<String> = None;
        while let Some(item) = stream.next().await {
            match item.unwrap() {
                crate::chat::StreamEvent::Done => break,
                crate::chat::StreamEvent::Chunk(Value::Null) => continue,
                crate::chat::StreamEvent::Chunk(v) => {
                    if let Some(u) = v.get("usage") {
                        usage = Some(u.clone());
                    }
                    if let Some(c) = v["choices"][0]["delta"]["content"].as_str() {
                        text.push_str(c);
                    }
                    if let Some(r) = v["choices"][0]["delta"]["reasoning_content"].as_str() {
                        reasoning.push_str(r);
                    }
                    if let Some(fr) = v["choices"][0]["finish_reason"].as_str() {
                        finish = Some(fr.to_string());
                    }
                }
            }
        }
        assert_eq!(text, "你好");
        assert_eq!(reasoning, "思考");
        assert_eq!(usage.unwrap()["total_tokens"], 7);
        assert_eq!(finish.as_deref(), Some("stop"));
    }

    #[tokio::test]
    async fn trae_stream_surfaces_error_event() {
        use futures_util::StreamExt;
        let raw = "event: error\ndata: {\"code\":\"4015\",\"message\":\"风控\"}\n\n";
        let bytes_stream = futures_util::stream::iter(vec![Ok::<bytes::Bytes, std::io::Error>(
            bytes::Bytes::from_static(raw.as_bytes()),
        )]);
        let mut stream = trae_stream(bytes_stream, "m".to_string());
        let err = stream.next().await.unwrap().err().expect("应错误");
        assert_eq!(err.code, "4015");
    }
}
