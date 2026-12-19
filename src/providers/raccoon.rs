//! 商汤小浣熊（Raccoon / xiaohuanxiong.com）适配器。
//!
//! 上游是**标准 OpenAI** `chat/completions` 形状（`data: {choices:[{delta}]}`、
//! `data: [DONE]`），鉴权用网页会话 JWT（`Authorization: Bearer`），并且**必须**
//! 带上设备头（`x-client-device-id` 等）：设备绑定后不带设备标识会被判
//! `200108/200109` 风控。协议事实源：`justin0406/raccoon2api-hub` 与
//! `RobbsLuo/Coding2API` 的 raccoon 通道。
//!
//! 模型目录：`GET /api/web/llm/v2/model_catalog` → `data.categories[].models[]`。

use std::time::Duration;

use futures_util::Stream;
use serde_json::{json, Value};

use super::common;
use super::{AccountContext, ProvFuture, ProviderAdapter, ProviderError};
use crate::chat::EventStream;
use crate::models::ModelInfo;

pub struct RaccoonAdapter;

const RACCOON_HOST: &str = "https://xiaohuanxiong.com";
const EP_CHAT: &str = "/api/web/llm/v2/chat/completions";
const EP_MODELS: &str = "/api/web/llm/v2/model_catalog";
const OFFICIAL_UA: &str = "AsyncOpenAI/Python 2.8.0";

fn host(ctx: &AccountContext) -> String {
    ctx.opt("base")
        .map(|b| b.trim_end_matches('/').to_string())
        .unwrap_or_else(|| RACCOON_HOST.to_string())
}

/// 稳定派生设备 id（同账号长期不变，避免每次请求都像一台新设备）。
fn device_id(ctx: &AccountContext) -> String {
    if let Some(d) = ctx.opt("device_id") {
        return d.to_string();
    }
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"raccoon-device");
    h.update(ctx.account.id.as_bytes());
    format!("web-{}", hex::encode(&h.finalize()[..16]))
}

fn headers(ctx: &AccountContext, accept: &str) -> Vec<(String, String)> {
    let token = ctx.token();
    let origin = host(ctx);
    let dev = device_id(ctx);
    vec![
        ("Authorization".into(), format!("Bearer {token}")),
        ("Content-Type".into(), "application/json".into()),
        ("Accept".into(), accept.into()),
        ("User-Agent".into(), OFFICIAL_UA.into()),
        ("Accept-Language".into(), "zh-CN,zh;q=0.9".into()),
        ("x-client-device-id".into(), dev),
        ("x-client-platform".into(), "web".into()),
        ("x-client-version".into(), "156.0.0.0".into()),
        ("x-raccoon-language".into(), "zh".into()),
        ("Origin".into(), origin.clone()),
        ("Referer".into(), format!("{origin}/work/home?lang=zh")),
    ]
}

fn prepare_body(body: &Value, model: &str) -> Value {
    let mut b = body.clone();
    b["messages"] = body.get("messages").cloned().unwrap_or_else(|| json!([]));
    if let Some(messages) = b.get_mut("messages").and_then(|m| m.as_array_mut()) {
        for m in messages.iter_mut() {
            if m.get("role").and_then(|r| r.as_str()) == Some("developer") {
                m["role"] = json!("system");
            }
        }
    }
    b["model"] = json!(model);
    b["stream"] = json!(true);
    let so = b
        .get("stream_options")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let mut so = so;
    so["include_usage"] = json!(true);
    b["stream_options"] = so;
    if let Some(o) = b.as_object_mut() {
        o.remove("safety_identifier");
        o.remove("previous_response_id");
    }
    b
}

fn parse_models(value: &Value) -> Vec<ModelInfo> {
    let categories = value
        .get("data")
        .and_then(|d| d.get("categories"))
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out: Vec<ModelInfo> = Vec::new();
    for category in categories {
        let Some(items) = category.get("models").and_then(|m| m.as_array()) else {
            continue;
        };
        for item in items {
            let id = item
                .get("name")
                .or_else(|| item.get("model_name"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let Some(id) = id else { continue };
            if out.iter().any(|m| m.id.eq_ignore_ascii_case(&id)) {
                continue;
            }
            let tags: Vec<String> = item
                .get("tags")
                .and_then(|t| t.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_ascii_lowercase()))
                        .collect()
                })
                .unwrap_or_default();
            let mut info = ModelInfo::new(id.clone(), "raccoon");
            info.name = Some(id.clone());
            info.supports_images = tags.iter().any(|t| t == "vision");
            out.push(info);
        }
    }
    out
}

fn raccoon_stream<S, E>(bytes: S, model: String) -> EventStream
where
    S: Stream<Item = Result<bytes::Bytes, E>> + Send + 'static,
    E: std::error::Error + Send + 'static,
{
    // 小浣熊会在每个 chunk 回显 model；未知模型会静默回落默认模型——把
    // chunk 里的 model 统一改写成请求的模型，避免客户端「问 A 答 B」。
    let model_for_chunk = model.clone();
    common::openai_chunk_stream(bytes, move |chunk| {
        let mut out = chunk.clone();
        out["model"] = json!(model_for_chunk);
        vec![out]
    })
}

impl ProviderAdapter for RaccoonAdapter {
    fn list_models<'a>(&'a self, ctx: AccountContext<'a>) -> ProvFuture<'a, Vec<ModelInfo>> {
        Box::pin(async move {
            if ctx.token().is_empty() {
                return Err(ProviderError::client(
                    axum::http::StatusCode::UNAUTHORIZED,
                    "missing_token",
                    "小浣熊账号缺少会话 token",
                ));
            }
            let url = format!("{}{EP_MODELS}", host(&ctx));
            let mut req = ctx.http.get(&url).timeout(Duration::from_secs(20));
            for (k, v) in headers(&ctx, "application/json") {
                req = req.header(k, v);
            }
            let resp = req.send().await.map_err(|e| {
                ProviderError::new(
                    axum::http::StatusCode::BAD_GATEWAY,
                    "upstream_network_error",
                    format!("小浣熊模型目录请求失败: {e}"),
                )
            })?;
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(ProviderError::new(
                    axum::http::StatusCode::from_u16(status.as_u16())
                        .unwrap_or(axum::http::StatusCode::BAD_GATEWAY),
                    format!("upstream_{}", status.as_u16()),
                    format!(
                        "小浣熊模型目录 HTTP {status}: {}",
                        text.chars().take(400).collect::<String>()
                    ),
                ));
            }
            let value: Value = serde_json::from_str(&text).map_err(|e| {
                ProviderError::new(
                    axum::http::StatusCode::BAD_GATEWAY,
                    "upstream_bad_json",
                    format!("小浣熊模型目录非 JSON: {e}"),
                )
            })?;
            Ok(parse_models(&value))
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
                    "小浣熊账号缺少会话 token",
                ));
            }
            let url = format!("{}{EP_CHAT}", host(&ctx));
            let prepared = prepare_body(&body, &model);
            let payload = serde_json::to_vec(&prepared).map_err(|e| {
                ProviderError::client(
                    axum::http::StatusCode::BAD_REQUEST,
                    "serialize_error",
                    format!("序列化小浣熊请求失败: {e}"),
                )
            })?;
            let mut req = ctx.http.post(&url).body(payload);
            for (k, v) in headers(&ctx, "text/event-stream") {
                req = req.header(k, v);
            }
            let resp = req.send().await.map_err(|e| {
                ProviderError::new(
                    axum::http::StatusCode::BAD_GATEWAY,
                    "upstream_network_error",
                    format!("小浣熊请求失败: {e}"),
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
                        "小浣熊 HTTP {status}: {}",
                        text.chars().take(400).collect::<String>()
                    ),
                ));
            }
            Ok(raccoon_stream(resp.bytes_stream(), model))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_categories() {
        let v = json!({"data": {"categories": [
            {"models": [
                {"name": "sn-glm-5-3", "tags": ["reasoning"]},
                {"name": "step-2-vision", "tags": ["vision"]}
            ]}
        ]}});
        let models = parse_models(&v);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "sn-glm-5-3");
        assert!(models[1].supports_images);
    }

    #[test]
    fn prepare_forces_stream_and_system() {
        let body = json!({"messages": [{"role": "developer", "content": "x"}], "stream": false});
        let out = prepare_body(&body, "sn-glm-5-3");
        assert_eq!(out["stream"], true);
        assert_eq!(out["messages"][0]["role"], "system");
        assert_eq!(out["stream_options"]["include_usage"], true);
    }
}
