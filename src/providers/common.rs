//! provider 适配层共用的工具：OpenAI chunk 构造、usage 归一、把一个
//! OpenAI 形状的上游 SSE 字节流转成 `EventStream`、以及把 chunk 流聚合成
//! 完整 `chat.completion`。

use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};

use crate::chat::{ApiError, EventStream, StreamEvent};

/// 上游「连续多久没有读到任何字节」判定为死流。与 chat 内部口径一致。
pub const IDLE_READ_TIMEOUT: Duration = Duration::from_secs(300);
/// 无数据时给客户端补的 SSE 注释帧间隔。
pub const KEEPALIVE: Duration = Duration::from_secs(15);

pub fn chatcmpl_id() -> String {
    format!("chatcmpl-{}", crate::chat::uuid_ish())
}

/// 构造一帧 `chat.completion.chunk`（单 choice）。
pub fn make_chunk(id: &str, model: &str, delta: Value, finish: Option<&str>) -> Value {
    json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "delta": delta,
            "finish_reason": finish,
        }],
    })
}

pub fn content_chunk(id: &str, model: &str, text: &str) -> Value {
    make_chunk(id, model, json!({"content": text}), None)
}

pub fn reasoning_chunk(id: &str, model: &str, text: &str) -> Value {
    make_chunk(id, model, json!({"reasoning_content": text}), None)
}

/// 一帧只带 usage、choices 为空（OpenAI include_usage 约定）。
pub fn usage_chunk(id: &str, model: &str, usage: Value) -> Value {
    json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [],
        "usage": usage,
    })
}

/// 把上游 OpenAI usage 归一成带 details 的稳定形状。
pub fn normalize_usage(raw: &Value, credit: bool) -> Value {
    let pi = raw
        .get("prompt_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let ci = raw
        .get("completion_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let total = raw
        .get("total_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(pi + ci);
    let reasoning = raw
        .get("completion_tokens_details")
        .and_then(|d| d.get("reasoning_tokens"))
        .and_then(|v| v.as_i64())
        .or_else(|| raw.get("reasoning_tokens").and_then(|v| v.as_i64()))
        .unwrap_or(0);
    let cached = raw
        .get("prompt_tokens_details")
        .and_then(|d| d.get("cached_tokens"))
        .and_then(|v| v.as_i64())
        .or_else(|| raw.get("cached_tokens").and_then(|v| v.as_i64()))
        .unwrap_or(0);
    let mut out = json!({
        "prompt_tokens": pi,
        "completion_tokens": ci,
        "total_tokens": total,
    });
    if reasoning > 0 {
        out["completion_tokens_details"] = json!({"reasoning_tokens": reasoning});
    }
    if cached > 0 {
        out["prompt_tokens_details"] = json!({"cached_tokens": cached});
    }
    if credit {
        if let Some(c) = raw.get("credit").and_then(|v| v.as_f64()) {
            out["credit"] = json!(c);
        }
    }
    out
}

/// 把上游错误 chunk（`{"error": {...}}` 或 `{"error":"..."}`）解析成 ApiError。
pub fn error_from_value(payload: &Value) -> Option<ApiError> {
    let err = payload.get("error")?;
    if err.is_null() {
        return None;
    }
    let (code, msg) = if let Some(s) = err.as_str() {
        ("upstream_error".to_string(), s.to_string())
    } else {
        (
            err.get("code")
                .map(|c| {
                    c.as_str()
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| c.to_string())
                })
                .unwrap_or_else(|| "upstream_error".to_string()),
            err.get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("上游返回错误")
                .to_string(),
        )
    };
    let status = axum::http::StatusCode::from_u16(
        code.rsplit('.')
            .next()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|s| (400..=599).contains(s))
            .unwrap_or(502),
    )
    .unwrap_or(axum::http::StatusCode::BAD_GATEWAY);
    Some(ApiError::new(status, code, msg))
}

/// 一个「上游是标准 OpenAI chat.completion.chunk SSE」的 provider（WorkBuddy、
/// Raccoon）直接复用的字节流 → `EventStream` 转换器。
///
/// `map` 可对每个 chunk 做渠道私有修整（补缺省、改写 content 等），返回要下发的
/// chunk 列表（通常 1 个）。空返回表示丢弃该帧。
pub fn openai_chunk_stream<S, E, F>(bytes: S, mut map: F) -> EventStream
where
    S: Stream<Item = Result<Bytes, E>> + Send + 'static,
    E: std::error::Error + Send + 'static,
    F: FnMut(&Value) -> Vec<Value> + Send + 'static,
{
    Box::pin(async_stream::stream! {
        let mut buffer: Vec<u8> = Vec::new();
        let mut bytes = Box::pin(bytes);
        let mut ticker = tokio::time::interval(KEEPALIVE);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;
        let mut idle = Box::pin(tokio::time::sleep(IDLE_READ_TIMEOUT));
        let mut done = false;

        'outer: loop {
            tokio::select! {
                chunk = bytes.next() => {
                    idle.as_mut().reset(tokio::time::Instant::now() + IDLE_READ_TIMEOUT);
                    match chunk {
                        Some(Ok(chunk)) => buffer.extend_from_slice(&chunk),
                        Some(Err(e)) => {
                            yield Err(ApiError::new(
                                axum::http::StatusCode::BAD_GATEWAY,
                                "upstream_network_error",
                                format!("读取上游流失败: {e}"),
                            ));
                            return;
                        }
                        None => break,
                    }
                    while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = buffer.drain(..=pos).collect();
                        let line = String::from_utf8_lossy(&line[..line.len() - 1]);
                        let trimmed = line.trim();
                        let Some(payload) = trimmed.strip_prefix("data:") else { continue };
                        let payload = payload.trim();
                        if payload.is_empty() { continue; }
                        if payload == "[DONE]" { done = true; break 'outer; }
                        let Ok(value) = serde_json::from_str::<Value>(payload) else { continue };
                        if let Some(err) = error_from_value(&value) {
                            yield Err(err);
                            return;
                        }
                        for out in map(&value) {
                            yield Ok(StreamEvent::Chunk(out));
                        }
                    }
                }
                _ = idle.as_mut() => {
                    yield Err(ApiError::new(
                        axum::http::StatusCode::GATEWAY_TIMEOUT,
                        "upstream_idle_timeout",
                        "上游流长时间无任何数据",
                    ));
                    return;
                }
                _ = ticker.tick() => yield Ok(StreamEvent::Chunk(Value::Null)),
            }
        }
        let _ = done;
        yield Ok(StreamEvent::Done);
    })
}

/// 把一条 `EventStream` 聚合成一个完整 `chat.completion`（非流式客户端用）。
///
/// 与 codearts 的 `parse_sse_bytes` 语义一致：拼接 content / reasoning / tool
/// calls 增量，取最后一个 usage 与 finish_reason。
pub async fn aggregate(mut stream: EventStream, model: &str) -> Result<Value, ApiError> {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls: std::collections::BTreeMap<i64, Value> = std::collections::BTreeMap::new();
    let mut usage: Option<Value> = None;
    let mut finish: Option<String> = None;

    while let Some(item) = stream.next().await {
        let event = item?;
        let chunk = match event {
            StreamEvent::Done => break,
            StreamEvent::Chunk(Value::Null) => continue,
            StreamEvent::Chunk(v) => v,
        };
        if let Some(u) = chunk.get("usage").filter(|u| !u.is_null()) {
            usage = Some(u.clone());
        }
        let Some(choices) = chunk.get("choices").and_then(|c| c.as_array()) else {
            continue;
        };
        for choice in choices {
            if let Some(fr) = choice.get("finish_reason").and_then(|v| v.as_str()) {
                if !fr.is_empty() && fr != "null" {
                    finish = Some(fr.to_string());
                }
            }
            let Some(delta) = choice.get("delta") else {
                continue;
            };
            if let Some(s) = delta.get("content").and_then(|v| v.as_str()) {
                text.push_str(s);
            }
            if let Some(s) = delta.get("reasoning_content").and_then(|v| v.as_str()) {
                reasoning.push_str(s);
            }
            if let Some(calls) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                for call in calls {
                    let idx = call.get("index").and_then(|v| v.as_i64()).unwrap_or(0);
                    let entry = tool_calls.entry(idx).or_insert_with(|| {
                        json!({"id": Value::Null, "type": "function",
                               "function": {"name": "", "arguments": ""}})
                    });
                    if let Some(id) = call.get("id").and_then(|v| v.as_str()) {
                        if !id.is_empty() {
                            entry["id"] = json!(id);
                        }
                    }
                    if let Some(f) = call.get("function") {
                        if let Some(name) = f.get("name").and_then(|v| v.as_str()) {
                            let prev = entry["function"]["name"].as_str().unwrap_or("");
                            entry["function"]["name"] = json!(format!("{prev}{name}"));
                        }
                        if let Some(args) = f.get("arguments").and_then(|v| v.as_str()) {
                            let prev = entry["function"]["arguments"].as_str().unwrap_or("");
                            entry["function"]["arguments"] = json!(format!("{prev}{args}"));
                        }
                    }
                }
            }
        }
    }

    let has_tools = !tool_calls.is_empty();
    let mut message = json!({"role": "assistant", "content": text});
    if !reasoning.is_empty() {
        message["reasoning_content"] = json!(reasoning);
    }
    if has_tools {
        message["tool_calls"] = Value::Array(tool_calls.into_values().collect());
    }
    let finish_reason = finish.unwrap_or_else(|| {
        if has_tools {
            "tool_calls".to_string()
        } else {
            "stop".to_string()
        }
    });
    let mut result = json!({
        "id": chatcmpl_id(),
        "object": "chat.completion",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": finish_reason,
        }],
    });
    if let Some(u) = usage {
        result["usage"] = u;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_normalizes_details() {
        let raw = json!({"prompt_tokens": 10, "completion_tokens": 5,
            "completion_tokens_details": {"reasoning_tokens": 3}});
        let u = normalize_usage(&raw, false);
        assert_eq!(u["total_tokens"], 15);
        assert_eq!(u["completion_tokens_details"]["reasoning_tokens"], 3);
    }

    #[test]
    fn error_value_extracts_status() {
        let v = json!({"error": {"code": "429", "message": "busy"}});
        let e = error_from_value(&v).unwrap();
        assert_eq!(e.status, axum::http::StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn aggregate_collects_text_and_tools() {
        let chunks = vec![
            Ok(StreamEvent::Chunk(content_chunk("x", "m", "he"))),
            Ok(StreamEvent::Chunk(content_chunk("x", "m", "llo"))),
            Ok(StreamEvent::Chunk(make_chunk(
                "x",
                "m",
                json!({"tool_calls":[{"index":0,"id":"c1","function":{"name":"Bash","arguments":"{}"}}]}),
                Some("tool_calls"),
            ))),
            Ok(StreamEvent::Chunk(usage_chunk(
                "x",
                "m",
                json!({"total_tokens": 7}),
            ))),
            Ok(StreamEvent::Done),
        ];
        let stream: EventStream = Box::pin(futures_util::stream::iter(chunks));
        let out = aggregate(stream, "m").await.unwrap();
        assert_eq!(out["choices"][0]["message"]["content"], "hello");
        assert_eq!(out["usage"]["total_tokens"], 7);
    }

    #[tokio::test]
    async fn openai_chunk_stream_translates_upstream_sse() {
        // 模拟 WorkBuddy / Raccoon 的标准 OpenAI SSE（含中间空行、[DONE]）。
        let raw = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"你\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"好\",\"reasoning_content\":\"想\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\n",
            "data: [DONE]\n\n",
        );
        let bytes_stream = futures_util::stream::iter(vec![Ok::<Bytes, std::io::Error>(
            Bytes::from_static(raw.as_bytes()),
        )]);
        let stream = openai_chunk_stream(bytes_stream, |v| vec![v.clone()]);
        let out = aggregate(stream, "wb/test-model").await.unwrap();
        assert_eq!(out["choices"][0]["message"]["content"], "你好");
        assert_eq!(out["choices"][0]["finish_reason"], "stop");
        assert_eq!(out["usage"]["total_tokens"], 5);
    }

    #[tokio::test]
    async fn openai_chunk_stream_surfaces_error_frame() {
        let raw = "data: {\"error\":{\"code\":\"429\",\"message\":\"busy\"}}\n\n";
        let bytes_stream = futures_util::stream::iter(vec![Ok::<Bytes, std::io::Error>(
            Bytes::from_static(raw.as_bytes()),
        )]);
        let mut stream = openai_chunk_stream(bytes_stream, |v| vec![v.clone()]);
        let item = stream.next().await.unwrap();
        let err = item.err().expect("应为错误");
        assert_eq!(err.status, axum::http::StatusCode::TOO_MANY_REQUESTS);
    }
}
