//! WorkBuddy / CodeBuddy 适配器。
//!
//! 上游是「OpenAI 形状」的 SSE（`data: {choices:[{delta...}]}`，`data: [DONE]`
//! 结束），区别主要在**请求头指纹**：Tencent 校验 CLI 版本 / SDK / 会话链路头，
//! 缺失会被判为「非官方调用」并回 `11128` 渠道风控。协议事实源：
//! `wnddd839/buddy-proxy`（Go）与 `RobbsLuo/Coding2API`（Python）的
//! codebuddy 通道。
//!
//! 站点：`site=domestic` → `www.workbuddy.cn`，`site=intl` → `www.workbuddy.ai`。
//! WorkBuddy 走 IDE（VSCode）头，Chat 路径 `/v2/chat/completions`，
//! 模型目录 `GET /v3/config`。

use std::time::Duration;

use serde_json::{json, Value};

use super::common;
use super::{AccountContext, ProvFuture, ProviderAdapter, ProviderError};
use crate::chat::EventStream;
use crate::models::ModelInfo;

pub struct WorkBuddyAdapter;

const CHAT_PATH: &str = "/v2/chat/completions";
const CONFIG_PATH: &str = "/v3/config";

// WorkBuddy（IDE）指纹常量，取自 buddy-proxy `DefaultWorkBuddy*`。
const WB_IDE_VERSION: &str = "1.119.0";
const WB_PRODUCT_VERSION: &str = "4.9.29177644";
const CLI_VERSION: &str = "2.107.0";
const SDK_VERSION: &str = "6.25.0";
const NODE_VERSION: &str = "v24.11.1";

fn base_url(ctx: &AccountContext) -> String {
    if let Some(base) = ctx.opt("base") {
        return base.trim_end_matches('/').to_string();
    }
    match ctx.opt("site").unwrap_or("domestic") {
        "intl" | "global" | "international" => "https://www.workbuddy.ai".to_string(),
        _ => "https://www.workbuddy.cn".to_string(),
    }
}

fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "www.workbuddy.cn".to_string())
}

fn is_intl(ctx: &AccountContext) -> bool {
    matches!(
        ctx.opt("site").unwrap_or("domestic"),
        "intl" | "global" | "international"
    )
}

fn build_headers(ctx: &AccountContext, base: &str, model: &str) -> Vec<(String, String)> {
    let host = host_of(base);
    let token = ctx.token();
    let conv = uuid_like();
    let req_id = uuid_like();
    let msg_id = uuid_like();
    let mut h: Vec<(String, String)> = vec![
        ("Authorization".into(), format!("Bearer {token}")),
        ("Content-Type".into(), "application/json".into()),
        ("Accept".into(), "application/json".into()),
        ("X-Requested-With".into(), "XMLHttpRequest".into()),
        ("X-Conversation-ID".into(), conv.clone()),
        ("X-Conversation-Request-ID".into(), req_id.clone()),
        ("X-Conversation-Message-ID".into(), msg_id.clone()),
        ("X-Request-ID".into(), req_id),
        ("X-Agent-Intent".into(), "craft".into()),
        ("X-Agent-Purpose".into(), "conversation".into()),
        // WorkBuddy 走 IDE 指纹
        ("X-IDE-Type".into(), "VSCode".into()),
        ("X-IDE-Name".into(), "VSCode".into()),
        ("X-IDE-Version".into(), WB_IDE_VERSION.into()),
        ("X-Product-Version".into(), WB_PRODUCT_VERSION.into()),
        ("X-Env-ID".into(), "production".into()),
        ("X-Product".into(), "SaaS".into()),
        ("X-Domain".into(), host.clone()),
        ("Host".into(), host),
        (
            "User-Agent".into(),
            format!("VSCode/{WB_IDE_VERSION} WorkBuddy/{WB_PRODUCT_VERSION}"),
        ),
        // OpenAI JS SDK 指纹（部分网关会校验）
        ("x-stainless-lang".into(), "js".into()),
        ("x-stainless-package-version".into(), SDK_VERSION.into()),
        ("x-stainless-runtime".into(), "node".into()),
        ("x-stainless-runtime-version".into(), NODE_VERSION.into()),
    ];
    if let Some(uid) = ctx.opt("user_id") {
        h.push(("X-User-Id".into(), uid.to_string()));
    }
    // 客户端版本可被账号覆盖（上游偶发校验具体值）。
    if let Some(cli) = ctx.opt("cli_version") {
        h.push(("X-IDE-Version".into(), cli.to_string()));
        h.push((
            "User-Agent".into(),
            format!("VSCode/{cli} WorkBuddy/{WB_PRODUCT_VERSION}"),
        ));
    }
    let _ = model;
    let _ = CLI_VERSION;
    h
}

fn uuid_like() -> String {
    // 用 16 字节随机量拼一个 UUID 形状（无需引入 uuid crate）。
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    let h = hex::encode(b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// OpenAI 请求体 → WorkBuddy 请求体。
fn prepare_body(ctx: &AccountContext, body: &Value, model: &str) -> Value {
    let mut b = body.clone();
    b["model"] = json!(model);
    b["stream"] = json!(true);
    // developer → system（腾讯后端不认 developer，会判 11128）
    if let Some(messages) = b.get_mut("messages").and_then(|m| m.as_array_mut()) {
        for m in messages.iter_mut() {
            if m.get("role").and_then(|r| r.as_str()) == Some("developer") {
                m["role"] = json!("system");
            }
        }
        // 国际站要求首条是 system，否则整单 400/11128；国内站不强制。
        if is_intl(ctx) {
            let need = messages
                .first()
                .and_then(|m| m.get("role"))
                .and_then(|r| r.as_str())
                != Some("system");
            if need {
                let sys = ctx.default_system.unwrap_or("You are a helpful assistant.");
                messages.insert(0, json!({"role": "system", "content": sys}));
            }
        }
    }
    // 官方 CLI 的标准特征字段
    if let Some(o) = b.as_object_mut() {
        o.entry("enable_thinking".to_string())
            .or_insert(json!(true));
        o.entry("reasoning_effort".to_string())
            .or_insert(json!("medium"));
    }
    let stream_options = b
        .get("stream_options")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let mut so = stream_options;
    so["include_usage"] = json!(true);
    b["stream_options"] = so;
    // 上游不认这些字段
    if let Some(o) = b.as_object_mut() {
        o.remove("safety_identifier");
        o.remove("previous_response_id");
    }
    b
}

fn parse_models(value: &Value) -> Vec<ModelInfo> {
    // data.models / models / data（裸数组）。availableModels 为字符串数组时过滤。
    let rows = value
        .get("data")
        .and_then(|d| d.get("models"))
        .and_then(|m| m.as_array())
        .or_else(|| value.get("models").and_then(|m| m.as_array()))
        .or_else(|| value.get("data").and_then(|m| m.as_array()))
        .cloned()
        .unwrap_or_default();
    let allowed: Option<Vec<String>> = value
        .get("data")
        .and_then(|d| d.get("availableModels"))
        .or_else(|| value.get("availableModels"))
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        });
    let mut out: Vec<ModelInfo> = Vec::new();
    for row in rows {
        let id = row
            .get("id")
            .or_else(|| row.get("modelId"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let Some(id) = id else { continue };
        if id.is_empty() {
            continue;
        }
        if let Some(ref allow) = allowed {
            if !allow.is_empty() && !allow.iter().any(|a| a == &id) {
                continue;
            }
        }
        if out.iter().any(|m| m.id == id) {
            continue;
        }
        let mut info = ModelInfo::new(id.clone(), "workbuddy");
        info.name = row
            .get("name")
            .or_else(|| row.get("label"))
            .or_else(|| row.get("displayName"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or(Some(id.clone()));
        info.supports_images =
            truthy(row.get("supportsImages")) || truthy(row.get("supportsImage"));
        info.context_window = row
            .get("maxInputTokens")
            .and_then(|v| v.as_i64())
            .filter(|v| *v > 0);
        info.max_tokens = row
            .get("maxOutputTokens")
            .and_then(|v| v.as_i64())
            .filter(|v| *v > 0);
        info.description = row
            .get("descriptionZh")
            .or_else(|| row.get("descriptionEn"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        out.push(info);
    }
    out
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().map(|x| x != 0).unwrap_or(false),
        Some(Value::String(s)) => matches!(s.to_ascii_lowercase().as_str(), "true" | "1" | "yes"),
        _ => false,
    }
}

impl ProviderAdapter for WorkBuddyAdapter {
    fn list_models<'a>(&'a self, ctx: AccountContext<'a>) -> ProvFuture<'a, Vec<ModelInfo>> {
        Box::pin(async move {
            if ctx.token().is_empty() {
                return Err(ProviderError::client(
                    axum::http::StatusCode::UNAUTHORIZED,
                    "missing_token",
                    "WorkBuddy 账号缺少 token",
                ));
            }
            let base = base_url(&ctx);
            let url = format!("{base}{CONFIG_PATH}");
            let headers = build_headers(&ctx, &base, "");
            let mut req = ctx.http.get(&url);
            for (k, v) in &headers {
                req = req.header(k, v);
            }
            let resp = req
                .timeout(Duration::from_secs(20))
                .send()
                .await
                .map_err(|e| {
                    ProviderError::new(
                        axum::http::StatusCode::BAD_GATEWAY,
                        "upstream_network_error",
                        format!("WorkBuddy 模型目录请求失败: {e}"),
                    )
                })?;
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(ProviderError::new(
                    axum::http::StatusCode::from_u16(status.as_u16())
                        .unwrap_or(axum::http::StatusCode::BAD_GATEWAY),
                    format!("upstream_{}", status.as_u16()),
                    format!("WorkBuddy 模型目录 HTTP {status}: {}", truncate(&text)),
                ));
            }
            let value: Value = serde_json::from_str(&text).map_err(|e| {
                ProviderError::new(
                    axum::http::StatusCode::BAD_GATEWAY,
                    "upstream_bad_json",
                    format!("WorkBuddy 模型目录非 JSON: {e}"),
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
                    "WorkBuddy 账号缺少 token",
                ));
            }
            let base = base_url(&ctx);
            let url = format!("{base}{CHAT_PATH}");
            let headers = build_headers(&ctx, &base, &model);
            let prepared = prepare_body(&ctx, &body, &model);
            let payload = serde_json::to_vec(&prepared).map_err(|e| {
                ProviderError::client(
                    axum::http::StatusCode::BAD_REQUEST,
                    "serialize_error",
                    format!("序列化请求失败: {e}"),
                )
            })?;
            let mut req = ctx.http.post(&url).body(payload);
            for (k, v) in &headers {
                req = req.header(k, v);
            }
            let resp = req.send().await.map_err(|e| {
                ProviderError::new(
                    axum::http::StatusCode::BAD_GATEWAY,
                    "upstream_network_error",
                    format!("WorkBuddy 请求失败: {e}"),
                )
            })?;
            let status = resp.status();
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(ProviderError::new(
                    axum::http::StatusCode::from_u16(status.as_u16())
                        .unwrap_or(axum::http::StatusCode::BAD_GATEWAY),
                    format!("upstream_{}", status.as_u16()),
                    format!("WorkBuddy HTTP {status}: {}", truncate(&text)),
                ));
            }
            let model_for_chunk = model.clone();
            let stream = common::openai_chunk_stream(resp.bytes_stream(), move |chunk| {
                let mut out = chunk.clone();
                out["model"] = json!(model_for_chunk);
                vec![out]
            });
            Ok(stream)
        })
    }
}

fn truncate(s: &str) -> String {
    s.chars().take(400).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v3_config_models() {
        let v = json!({"data": {"models": [
            {"id": "glm-4.6", "name": "GLM-4.6", "supportsImages": true, "maxInputTokens": 128000, "maxOutputTokens": 8192},
            {"modelId": "kimi-k2", "label": "Kimi K2"}
        ]}});
        let models = parse_models(&v);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "glm-4.6");
        assert!(models[0].supports_images);
        assert_eq!(models[0].context_window, Some(128000));
        assert_eq!(models[1].id, "kimi-k2");
    }

    #[test]
    fn prepare_body_forces_stream_and_system() {
        let acc =
            crate::config::Account::provider("wb1".into(), crate::providers::Provider::WorkBuddy);
        let http = reqwest::Client::new();
        let dir = std::path::Path::new(".");
        let ctx = AccountContext {
            http: &http,
            account: &acc,
            env_dir: dir,
            default_system: None,
        };
        let body = json!({"messages": [{"role": "developer", "content": "hi"}], "stream": false});
        let prepared = prepare_body(&ctx, &body, "glm-4.6");
        assert_eq!(prepared["stream"], true);
        assert_eq!(prepared["messages"][0]["role"], "system");
        assert_eq!(prepared["stream_options"]["include_usage"], true);
    }
}
