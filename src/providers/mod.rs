//! 上游 provider 抽象。
//!
//! codearts2api 原本只对接华为云 CodeArts 一家上游。为了把 **WorkBuddy /
//! CodeBuddy**、**Trae**、**商汤小浣熊（Raccoon）** 也接进来，这里抽象出一条
//! 统一的 provider 边界：
//!
//! - CodeArts 保持原有实现（签名 + 目录同步 + 参数修复 + WAF 重试都在
//!   `models` / `chat` 里），只是被标记为「内置 provider」，行为零变化；
//! - 其余三家通过 [`ProviderAdapter`] 实现，只负责「把 OpenAI chat 请求翻译成
//!   上游协议、把上游 SSE 翻译回 OpenAI chunk 流」。账号路由、并发闸门、会话
//!   钉号、用量统计、轮换策略这些共享能力仍在 `chat` / `concurrency` / `rotate`
//!   里统一实现。
//!
//! 模型命名（对外 `/v1/models` 与路由）：
//! - CodeArts 模型 **不加前缀**（保持既有客户端接入不变）；
//! - 其余 provider 的模型加 `<prefix>/`，避免与 CodeArts 模型撞名：
//!   `wb/…`（WorkBuddy）、`trae/…`、`raccoon/…`。
//!
//! 路由规则见 [`Provider::from_model`]。

use std::path::Path;

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::chat::EventStream;
use crate::config::Account;
use crate::models::ModelInfo;

pub mod common;
pub mod login;
pub mod raccoon;
pub mod trae;
pub mod workbuddy;

/// 一次 provider 调用可借用的账号上下文。
pub struct AccountContext<'a> {
    pub http: &'a reqwest::Client,
    pub account: &'a Account,
    pub env_dir: &'a Path,
    /// 上游要求首条消息是 system 时的占位正文（WorkBuddy 国际站需要）。
    pub default_system: Option<&'a str>,
}

impl<'a> AccountContext<'a> {
    /// 取 provider 专属选项（Account.opts 里的字符串字段）。
    pub fn opt(&self, key: &str) -> Option<&str> {
        self.account.opt_str(key)
    }
    /// 账号的 Bearer / 会话 token。
    pub fn token(&self) -> &str {
        self.account.token.as_deref().unwrap_or("")
    }
}

/// provider 层错误（只用于「拿到流之前」的失败；流内错误直接以
/// `chat::ApiError` 从 [`EventStream`] 里 yield）。
#[derive(Debug, Clone)]
pub struct ProviderError {
    pub status: axum::http::StatusCode,
    pub code: String,
    pub message: String,
    /// 是否值得换下一个账号重试（账号级故障：限流/鉴权/额度/5xx）。
    pub switch_account: bool,
    /// 是否计入该账号的失败计数（能力/请求类错误不计）。
    pub account_failure: bool,
}

impl ProviderError {
    pub fn new(
        status: axum::http::StatusCode,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
            switch_account: status.is_server_error()
                || status == axum::http::StatusCode::TOO_MANY_REQUESTS,
            account_failure: true,
        }
    }

    /// 无法换号解决的客户端错误（模型不存在、请求非法）——不冷却账号。
    pub fn client(
        status: axum::http::StatusCode,
        code: impl Into<String>,
        msg: impl Into<String>,
    ) -> Self {
        Self {
            status,
            code: code.into(),
            message: msg.into(),
            switch_account: false,
            account_failure: false,
        }
    }

    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::client(
            axum::http::StatusCode::BAD_REQUEST,
            "invalid_request_error",
            msg,
        )
    }

    /// 映射成统一的 `chat::ApiError`（供路由层直接返回）。
    pub fn to_api_error(&self) -> crate::chat::ApiError {
        crate::chat::ApiError::new(self.status, self.code.clone(), self.message.clone())
    }
}

pub type ProvFuture<'a, T> = BoxFuture<'a, Result<T, ProviderError>>;

/// 一家上游 provider 需要实现的最小协议。
pub trait ProviderAdapter: Send + Sync {
    /// 拉取该账号可用的模型（上游 model id，不含前缀）。
    fn list_models<'a>(&'a self, ctx: AccountContext<'a>) -> ProvFuture<'a, Vec<ModelInfo>>;

    /// 发起一次聊天。入参 `model` 是**去掉前缀后的上游模型 id**，`body` 是
    /// 已归一到 OpenAI chat 的请求体。返回的流是 OpenAI `chat.completion.chunk`
    /// 形状（Trae 的内部事件已在适配层转换）；上游恒为流式，非流式由调用方聚合。
    fn stream_chat<'a>(
        &'a self,
        ctx: AccountContext<'a>,
        model: String,
        body: serde_json::Value,
        client_stream: bool,
    ) -> ProvFuture<'a, EventStream>;
}

/// 支持的 provider。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    CodeArts,
    WorkBuddy,
    Trae,
    Raccoon,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::CodeArts => "codearts",
            Provider::WorkBuddy => "workbuddy",
            Provider::Trae => "trae",
            Provider::Raccoon => "raccoon",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::CodeArts => "华为云 CodeArts",
            Provider::WorkBuddy => "WorkBuddy / CodeBuddy",
            Provider::Trae => "Trae",
            Provider::Raccoon => "商汤小浣熊",
        }
    }

    /// `/v1/models` 里该 provider 模型的 id 前缀（CodeArts 为空）。
    pub fn prefix(self) -> &'static str {
        match self {
            Provider::CodeArts => "",
            Provider::WorkBuddy => "wb",
            Provider::Trae => "trae",
            Provider::Raccoon => "raccoon",
        }
    }

    pub fn is_codearts(self) -> bool {
        matches!(self, Provider::CodeArts)
    }

    /// 该 provider 可选的站点 / 区域（写入 `Account.opts["site"]`）。
    /// 空值表示用默认站点；没有站点概念的 provider 返回空表。
    pub fn sites(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Provider::CodeArts | Provider::Raccoon => &[],
            Provider::WorkBuddy => &[("", "默认"), ("domestic", "国内版"), ("intl", "国际版")],
            Provider::Trae => &[("", "默认"), ("cn", "国内版"), ("intl", "国际版")],
        }
    }

    /// 未指定站点时使用的默认站点。
    pub fn default_site(self) -> &'static str {
        match self {
            Provider::Trae => "cn",
            _ => "domestic",
        }
    }

    /// 全部 provider，按面板展示顺序。
    pub fn all() -> [Provider; 4] {
        [
            Provider::CodeArts,
            Provider::WorkBuddy,
            Provider::Trae,
            Provider::Raccoon,
        ]
    }

    pub fn parse(value: &str) -> Option<Provider> {
        match value.trim().to_ascii_lowercase().as_str() {
            "codearts" | "" => Some(Provider::CodeArts),
            "workbuddy" | "wb" | "codebuddy" | "cb" => Some(Provider::WorkBuddy),
            "trae" => Some(Provider::Trae),
            "raccoon" | "xhx" | "sensetime" => Some(Provider::Raccoon),
            _ => None,
        }
    }

    /// 对外模型 id：给上游模型 id 加前缀。
    pub fn qualify(self, upstream_model: &str) -> String {
        let p = self.prefix();
        if p.is_empty() {
            upstream_model.to_string()
        } else {
            format!("{p}/{upstream_model}")
        }
    }

    /// 从对外模型 id 解析 provider 与上游模型 id。
    ///
    /// 只有带已知前缀的模型才路由到非 CodeArts provider；其余一律按 CodeArts
    /// 处理（保持既有客户端零改动）。
    pub fn from_model(model: &str) -> (Provider, String) {
        if let Some((head, rest)) = model.split_once('/') {
            if !rest.is_empty() {
                let provider = match head.to_ascii_lowercase().as_str() {
                    "wb" | "workbuddy" | "codebuddy" | "cb" => Some(Provider::WorkBuddy),
                    "trae" => Some(Provider::Trae),
                    "raccoon" | "xhx" | "sensetime" => Some(Provider::Raccoon),
                    _ => None,
                };
                if let Some(p) = provider {
                    return (p, rest.to_string());
                }
            }
        }
        (Provider::CodeArts, model.to_string())
    }

    /// 取该 provider 的适配器实例。
    pub fn adapter(self) -> Option<&'static dyn ProviderAdapter> {
        match self {
            Provider::CodeArts => None, // CodeArts 走 `models`/`chat` 里的原生实现
            Provider::WorkBuddy => Some(&workbuddy::WorkBuddyAdapter),
            Provider::Trae => Some(&trae::TraeAdapter),
            Provider::Raccoon => Some(&raccoon::RaccoonAdapter),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_routing() {
        assert_eq!(
            Provider::from_model("wb/glm-4.6"),
            (Provider::WorkBuddy, "glm-4.6".to_string())
        );
        assert_eq!(
            Provider::from_model("trae/deepseek-v4.1-flash"),
            (Provider::Trae, "deepseek-v4.1-flash".to_string())
        );
        assert_eq!(
            Provider::from_model("raccoon/step-2"),
            (Provider::Raccoon, "step-2".to_string())
        );
        // 未知前缀 / 无前缀一律回落 CodeArts
        assert_eq!(
            Provider::from_model("foo/bar"),
            (Provider::CodeArts, "foo/bar".to_string())
        );
        assert_eq!(
            Provider::from_model("deepseek-v4.1-flash"),
            (Provider::CodeArts, "deepseek-v4.1-flash".to_string())
        );
    }

    #[test]
    fn qualify_roundtrip() {
        for p in [Provider::WorkBuddy, Provider::Trae, Provider::Raccoon] {
            let q = p.qualify("model-x");
            let (bp, bare) = Provider::from_model(&q);
            assert_eq!(bp, p);
            assert_eq!(bare, "model-x");
        }
        assert_eq!(Provider::CodeArts.qualify("plain"), "plain");
    }
}
