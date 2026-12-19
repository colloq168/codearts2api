//! 非 CodeArts provider 的 OAuth 登录编排。
//!
//! 三种流程：
//! - **WorkBuddy / CodeBuddy**：`/v2/plugin/auth/state` 拿 authUrl，浏览器登录后
//!   后台轮询 `/v2/plugin/auth/token` 取 accessToken（poll 轨道，不需要回调）。
//! - **小浣熊**：`/code/authorize` 网页授权，回调带 `code`，再用
//!   `/login_with_authorization_code` 换票（callback 轨道 + 手动粘贴兜底）。
//! - **Trae（国内版）**：`/authorization` 登录页，回调带 `refreshToken`，再用
//!   `ExchangeToken` 换取 access token（callback 轨道 + 手动粘贴兜底）。
//!
//! 只做协议；不落盘、不登记账号（那在 `admin::save_provider_oauth` 里做）。
//! 协议事实源：coding2api 的 codebuddy/oauth、raccoon2api-hub、trae2api-hub。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};

use super::Provider;

/// 登录流程类型（决定前端是否需要回调粘贴框）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Poll,
    Callback,
}

impl Flow {
    pub fn as_str(self) -> &'static str {
        match self {
            Flow::Poll => "poll",
            Flow::Callback => "callback",
        }
    }
}

/// 发起登录返回。
#[derive(Clone, Debug)]
pub struct StartInfo {
    pub session_id: String,
    pub auth_url: String,
    pub flow: Flow,
    pub opened: bool,
}

/// 轮询返回。
#[derive(Clone, Debug)]
pub enum PollStatus {
    Pending,
    Done(Credential),
    Error(String),
}

/// 成功后拿到的可用凭证。
#[derive(Clone, Debug, Default)]
pub struct Credential {
    pub token: String,
    pub refresh_token: Option<String>,
    pub expires_at: i64,
    pub user_id: String,
    pub nickname: String,
    /// 额外需要写入账号 opts 的值（device_id / machine_id / api_host …）。
    pub extra_opts: HashMap<String, String>,
}

/// 单个登录会话的私有状态。
struct Session {
    provider: Provider,
    site: String,
    created_at: i64,
    /// 凭据已换取成功。
    done: bool,
    /// 已落盘（保存账号），避免 poll 与 callback 重复保存。
    saved: bool,
    error: Option<String>,
    // WorkBuddy：上游 state + 分阶段 token_data
    upstream_state: String,
    wb_token: Option<Value>,
    // Trae：PKCE verifier + 设备标识
    verifier: String,
    machine_id: String,
    device_id: String,
    // 成功结果缓存
    credential: Option<Credential>,
}

fn sessions() -> &'static Mutex<HashMap<String, Session>> {
    static CELL: OnceLock<Mutex<HashMap<String, Session>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn b64url(data: &[u8]) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    URL_SAFE_NO_PAD.encode(data)
}

fn uid_from_jwt(token: &str) -> String {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return String::new();
    }
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    let Ok(raw) = URL_SAFE_NO_PAD.decode(parts[1]) else {
        return String::new();
    };
    let Ok(v) = serde_json::from_slice::<Value>(&raw) else {
        return String::new();
    };
    v.get("sub")
        .or_else(|| v.get("uid"))
        .or_else(|| v.get("user_id"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

fn expires_at_from(v: &Value) -> i64 {
    for key in [
        "expires_at",
        "expiresAt",
        "TokenExpireAt",
        "tokenExpireAt",
        "ExpiredAt",
    ] {
        if let Some(n) = v.get(key).and_then(|x| x.as_i64()) {
            if n > 0 {
                // 毫秒 → 秒
                return if n > 10_000_000_000 { n / 1000 } else { n };
            }
        }
    }
    for key in ["expires_in", "TokenExpireDuration", "expiresIn"] {
        if let Some(n) = v.get(key).and_then(|x| x.as_i64()) {
            if n > 0 {
                return now() + n;
            }
        }
    }
    0
}

// ---------------------------------------------------------------------------
// 站点 / 主机
// ---------------------------------------------------------------------------

fn wb_base(site: &str) -> String {
    if let Ok(v) = std::env::var("CODEARTS_WB_BASE") {
        let v = v.trim();
        if !v.is_empty() {
            return v.trim_end_matches('/').to_string();
        }
    }
    match site {
        "intl" | "global" | "international" => "https://www.workbuddy.ai",
        _ => "https://www.workbuddy.cn",
    }
    .to_string()
}

fn trae_origin(site: &str) -> &'static str {
    match site {
        "intl" | "global" | "international" => "https://www.trae.ai",
        _ => "https://www.trae.cn",
    }
}

fn trae_oauth_host(site: &str) -> &'static str {
    match site {
        "intl" | "global" | "international" => "https://grow-normal.trae.ai",
        _ => "https://api.trae.com.cn",
    }
}

const RACCOON_ORIGIN: &str = "https://xiaohuanxiong.com";
const RACCOON_AUTH_BASE: &str = "https://xiaohuanxiong.com/api/web/auth/v1";

// ---------------------------------------------------------------------------
// 发起
// ---------------------------------------------------------------------------

pub async fn start(
    http: &reqwest::Client,
    provider: Provider,
    site: &str,
    callback_base: &str,
) -> Result<StartInfo, String> {
    match provider {
        Provider::WorkBuddy => start_workbuddy(http, site).await,
        Provider::Raccoon => Ok(start_raccoon(site, callback_base)),
        Provider::Trae => Ok(start_trae(http, site, callback_base).await?),
        Provider::CodeArts => Err("CodeArts 走独立的华为云登录".to_string()),
    }
}

async fn start_workbuddy(http: &reqwest::Client, site: &str) -> Result<StartInfo, String> {
    let base = wb_base(site);
    let host = url_host(&base);
    let headers = [
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/plain, */*"),
        ("User-Agent", "CLI/2.107.0 CodeBuddy/2.107.0"),
        ("X-Product", "SaaS"),
        ("X-Domain", &host),
        ("X-No-Authorization", "true"),
        ("X-No-User-Id", "true"),
    ];
    let resp = http
        .post(format!("{base}/v2/plugin/auth/state?platform=CLI"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/plain, */*")
        .header("User-Agent", "CLI/2.107.0 CodeBuddy/2.107.0")
        .header("X-Product", "SaaS")
        .header("X-Domain", &host)
        .header("X-No-Authorization", "true")
        .header("X-No-User-Id", "true")
        .json(&json!({}))
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("请求授权状态失败: {e}"))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("授权状态响应非 JSON: {e}"))?;
    let _ = headers;
    if !status.is_success() || body.get("code").and_then(|c| c.as_i64()) != Some(0) {
        return Err(format!(
            "上游拒绝授权申请: {}",
            body.to_string().chars().take(200).collect::<String>()
        ));
    }
    let data = body.get("data").cloned().unwrap_or(Value::Null);
    let auth_url = data
        .get("authUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let upstream_state = data
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if auth_url.is_empty() || upstream_state.is_empty() {
        return Err("上游授权响应缺少 authUrl/state".to_string());
    }
    let session_id = random_hex(16);
    put_session(
        session_id.clone(),
        Session {
            provider: Provider::WorkBuddy,
            site: site.to_string(),
            created_at: now(),
            done: false,
            saved: false,
            error: None,
            upstream_state,
            wb_token: None,
            verifier: String::new(),
            machine_id: String::new(),
            device_id: String::new(),
            credential: None,
        },
    );
    let opened = open_browser(&auth_url);
    Ok(StartInfo {
        session_id,
        auth_url,
        flow: Flow::Poll,
        opened,
    })
}

fn start_raccoon(site: &str, callback_base: &str) -> StartInfo {
    let state = random_hex(32);
    let redirect = format!(
        "{}/oauth/callback/provider",
        callback_base.trim_end_matches('/')
    );
    let query = urlencode(&[
        ("login_source", "desktop"),
        ("appname", "办公小浣熊客户端"),
        ("state", &state),
        ("redirect", &redirect),
        ("desktop_callback", "loopback"),
    ]);
    let auth_url = format!("{RACCOON_ORIGIN}/code/authorize?{query}");
    put_session(
        state.clone(),
        Session {
            provider: Provider::Raccoon,
            site: site.to_string(),
            created_at: now(),
            done: false,
            saved: false,
            error: None,
            upstream_state: state.clone(),
            wb_token: None,
            verifier: String::new(),
            machine_id: String::new(),
            device_id: String::new(),
            credential: None,
        },
    );
    let opened = open_browser(&auth_url);
    StartInfo {
        session_id: state,
        auth_url,
        flow: Flow::Callback,
        opened,
    }
}

async fn start_trae(
    http: &reqwest::Client,
    site: &str,
    callback_base: &str,
) -> Result<StartInfo, String> {
    let _ = http;
    let realm = if site == "intl" { "intl" } else { "cn" };
    let state = random_hex(16);
    let verifier = b64url(&random_bytes(32));
    let challenge = {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(verifier.as_bytes());
        b64url(&h.finalize())
    };
    let machine_id = random_hex(16);
    let device_id = {
        use rand::Rng;
        let mut s = String::new();
        let mut rng = rand::thread_rng();
        s.push(char::from(b'1' + rng.gen_range(0u8..9)));
        for _ in 0..15 {
            s.push(char::from(b'0' + rng.gen_range(0u8..10)));
        }
        s
    };
    let app_version = if realm == "intl" { "3.5.51" } else { "3.3.100" };
    let callback_url = format!(
        "{}/oauth/callback/provider",
        callback_base.trim_end_matches('/')
    );
    let query = urlencode(&[
        ("client_id", "ono9krqynydwx5"),
        ("login_version", "1"),
        ("auth_from", "trae"),
        ("login_channel", "native_ide"),
        ("plugin_version", "2.3.83560"),
        ("auth_type", "local"),
        ("hide_saas_login", "true"),
        ("redirect", "0"),
        ("login_trace_id", &state),
        ("auth_callback_url", &callback_url),
        ("machine_id", &machine_id),
        ("device_id", &device_id),
        ("x_device_id", &device_id),
        ("x_machine_id", &machine_id),
        ("x_device_type", "PC"),
        ("x_device_brand", "PC"),
        ("x_os_version", "PC"),
        ("x_env", ""),
        ("x_app_version", app_version),
        ("x_app_type", "stable"),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("channel_name", "common"),
    ]);
    let auth_url = format!("{}/authorization?{query}", trae_origin(site));
    put_session(
        state.clone(),
        Session {
            provider: Provider::Trae,
            site: site.to_string(),
            created_at: now(),
            done: false,
            saved: false,
            error: None,
            upstream_state: state.clone(),
            wb_token: None,
            verifier,
            machine_id,
            device_id,
            credential: None,
        },
    );
    let opened = open_browser(&auth_url);
    Ok(StartInfo {
        session_id: state,
        auth_url,
        flow: Flow::Callback,
        opened,
    })
}

// ---------------------------------------------------------------------------
// 轮询（WorkBuddy 专用；Raccoon/Trae 走回调完成）
// ---------------------------------------------------------------------------

pub async fn poll(http: &reqwest::Client, session_id: &str) -> PollStatus {
    let snapshot = {
        let guard = match sessions().lock() {
            Ok(g) => g,
            Err(e) => return PollStatus::Error(format!("会话锁异常: {e}")),
        };
        match guard.get(session_id) {
            None => return PollStatus::Error("登录会话不存在或已过期，请重新发起".to_string()),
            Some(s) => {
                if let Some(err) = &s.error {
                    return PollStatus::Error(err.clone());
                }
                if s.done {
                    return s
                        .credential
                        .clone()
                        .map(PollStatus::Done)
                        .unwrap_or(PollStatus::Pending);
                }
                // 过期清理（15 分钟）
                if now() - s.created_at > 900 {
                    return PollStatus::Error("登录超时，请重新发起".to_string());
                }
                (s.provider, s.site.clone(), s.upstream_state.clone())
            }
        }
    };

    if snapshot.0 != Provider::WorkBuddy {
        return PollStatus::Pending;
    }
    let (_, site, upstream_state) = snapshot;
    let base = wb_base(&site);
    let host = url_host(&base);

    // 阶段一：取 token
    let token_data = {
        let guard = sessions().lock().ok();
        guard
            .as_ref()
            .and_then(|g| g.get(session_id))
            .and_then(|s| s.wb_token.clone())
    };
    let token_data = match token_data {
        Some(t) => t,
        None => match fetch_wb_token(http, &base, &upstream_state).await {
            Ok(Some(t)) => {
                if let Ok(mut g) = sessions().lock() {
                    if let Some(s) = g.get_mut(session_id) {
                        s.wb_token = Some(t.clone());
                    }
                }
                t
            }
            Ok(None) => return PollStatus::Pending,
            Err(e) => {
                set_error(session_id, e.clone());
                return PollStatus::Error(e);
            }
        },
    };

    // 阶段二：取账号信息（可选，用于昵称/uid）
    let access = token_data
        .get("accessToken")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if access.is_empty() {
        let e = "授权响应缺少 accessToken".to_string();
        set_error(session_id, e.clone());
        return PollStatus::Error(e);
    }
    let user_id = token_data
        .get("user_id")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| uid_from_jwt(&access));
    let mut credential = Credential {
        token: access.clone(),
        refresh_token: token_data
            .get("refreshToken")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        expires_at: expires_at_from(&token_data),
        user_id: user_id.clone(),
        nickname: String::new(),
        extra_opts: HashMap::new(),
    };
    if let Some(domain) = token_data.get("domain").and_then(|v| v.as_str()) {
        if !domain.is_empty() {
            credential
                .extra_opts
                .insert("domain".to_string(), domain.to_string());
        }
    }
    // 昵称：尽力查询，失败不影响登录
    if let Ok(Some(acc)) = fetch_wb_account(http, &base, &upstream_state, &access, &host).await {
        let account = acc.get("account").cloned().unwrap_or(Value::Null);
        let nick = account
            .get("nickname")
            .or_else(|| acc.get("nickname"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !nick.is_empty() {
            credential.nickname = nick;
        }
        if credential.user_id.is_empty() {
            if let Some(uid) = acc
                .get("user_id")
                .or_else(|| acc.get("account_uid"))
                .and_then(|v| v.as_str())
            {
                credential.user_id = uid.to_string();
            }
        }
    }
    if credential.nickname.is_empty() {
        credential.nickname = if credential.user_id.is_empty() {
            "WorkBuddy 账号".to_string()
        } else {
            credential.user_id.clone()
        };
    }

    if let Ok(mut g) = sessions().lock() {
        if let Some(s) = g.get_mut(session_id) {
            s.done = true;
            s.credential = Some(credential.clone());
        }
    }
    PollStatus::Done(credential)
}

async fn fetch_wb_token(
    http: &reqwest::Client,
    base: &str,
    state: &str,
) -> Result<Option<Value>, String> {
    let resp = http
        .get(format!("{base}/v2/plugin/auth/token?state={state}"))
        .header("Accept", "application/json, text/plain, */*")
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("轮询 token 失败: {e}"))?;
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("token 响应非 JSON: {e}"))?;
    let code = body.get("code").and_then(|c| c.as_i64());
    match code {
        Some(11217) => Ok(None),
        Some(0) => {
            let data = body.get("data").cloned().unwrap_or(Value::Null);
            if data.get("accessToken").and_then(|v| v.as_str()).is_some() {
                Ok(Some(data))
            } else {
                Err("授权响应缺少 accessToken".to_string())
            }
        }
        other => Err(format!("上游拒绝: code={other:?}")),
    }
}

async fn fetch_wb_account(
    http: &reqwest::Client,
    base: &str,
    state: &str,
    access: &str,
    host: &str,
) -> Result<Option<Value>, String> {
    let resp = http
        .get(format!("{base}/v2/plugin/login/account?state={state}"))
        .header("Accept", "application/json, text/plain, */*")
        .header("Authorization", format!("Bearer {access}"))
        .header("X-Domain", host)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    if body.get("code").and_then(|c| c.as_i64()) == Some(0) {
        Ok(Some(body.get("data").cloned().unwrap_or(Value::Null)))
    } else {
        Ok(None)
    }
}

// ---------------------------------------------------------------------------
// 回调（Raccoon / Trae）：从回调查询参数完成换取
// ---------------------------------------------------------------------------

/// 完成一个回调登录。`params` 是回调 URL 的查询参数（GET）或手动粘贴解析结果。
pub async fn complete_callback(
    http: &reqwest::Client,
    params: &HashMap<String, String>,
) -> Result<(Provider, String, Credential), String> {
    // 先按 state 找会话；Trae 用 loginTraceID/state，Raccoon 用 state。
    let trace = params
        .get("state")
        .or_else(|| params.get("loginTraceID"))
        .or_else(|| params.get("login_trace_id"))
        .cloned()
        .unwrap_or_default();
    let (provider, site, verifier, machine_id, device_id, upstream_state) = {
        let guard = sessions().lock().map_err(|e| format!("会话锁异常: {e}"))?;
        let sess = guard
            .get(&trace)
            .ok_or_else(|| "找不到对应的登录会话（可能已过期），请重新发起".to_string())?;
        if sess.done {
            return Err("该登录会话已使用".to_string());
        }
        if now() - sess.created_at > 900 {
            return Err("登录会话已过期，请重新发起".to_string());
        }
        (
            sess.provider,
            sess.site.clone(),
            sess.verifier.clone(),
            sess.machine_id.clone(),
            sess.device_id.clone(),
            sess.upstream_state.clone(),
        )
    };

    let credential = match provider {
        Provider::Raccoon => complete_raccoon(http, params, &upstream_state).await?,
        Provider::Trae => {
            complete_trae(
                http,
                params,
                &site,
                &verifier,
                &machine_id,
                &device_id,
                &upstream_state,
            )
            .await?
        }
        other => return Err(format!("{} 不支持回调登录", other.as_str())),
    };
    let display = credential.nickname.clone();
    if let Ok(mut g) = sessions().lock() {
        if let Some(s) = g.get_mut(&trace) {
            s.done = true;
            s.credential = Some(credential.clone());
        }
    }
    Ok((provider, display, credential))
}

async fn complete_raccoon(
    http: &reqwest::Client,
    params: &HashMap<String, String>,
    expected_state: &str,
) -> Result<Credential, String> {
    let state = params.get("state").cloned().unwrap_or_default();
    if !state.is_empty() && state != expected_state {
        return Err("state 不匹配：这条回调不属于当前登录会话".to_string());
    }
    let code = params
        .get("code")
        .or_else(|| params.get("authorization_code"))
        .cloned()
        .unwrap_or_default();
    if code.is_empty() {
        return Err("回调缺少 code 授权码".to_string());
    }
    let resp = http
        .post(format!("{RACCOON_AUTH_BASE}/login_with_authorization_code"))
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .header("x-client-name", "@raccoon/office-desktop")
        .header("x-client-platform", "desktop-windows-x64")
        .header("x-client-version", "v1.1.0")
        .header("x-client-channel", "official")
        .json(&json!({ "authorization_code": code }))
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("换取小浣熊令牌失败: {e}"))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("换票响应非 JSON: {e}"))?;
    let code_str = body.get("code").map(|c| c.to_string()).unwrap_or_default();
    if !status.is_success() || (!code_str.is_empty() && code_str != "0" && code_str != "\"0\"") {
        return Err(format!(
            "小浣熊换票失败: {}",
            body.to_string().chars().take(200).collect::<String>()
        ));
    }
    let data = body.get("data").filter(|d| d.is_object()).unwrap_or(&body);
    let access = pick_str(data, &["access_token", "accessToken"]);
    let refresh = pick_str(data, &["refresh_token", "refreshToken"]);
    if access.is_empty() {
        return Err("小浣熊换票未返回 access_token".to_string());
    }
    let uid = {
        let u = pick_str(data, &["user_id", "uid", "userId"]);
        if u.is_empty() {
            uid_from_jwt(&access)
        } else {
            u
        }
    };
    let nickname = pick_str(
        data,
        &["office_org_name", "office_identity", "name", "nickname"],
    );
    // 拉一次 user_info 补 uid/昵称（失败不影响）
    let (uid, nickname) = enrich_raccoon_user(http, &access, uid, nickname).await;
    Ok(Credential {
        token: access.clone(),
        refresh_token: (!refresh.is_empty()).then_some(refresh),
        expires_at: expires_at_from(data),
        user_id: uid.clone(),
        nickname: if nickname.is_empty() {
            if uid.is_empty() {
                "小浣熊账号".to_string()
            } else {
                uid
            }
        } else {
            nickname
        },
        extra_opts: HashMap::new(),
    })
}

async fn enrich_raccoon_user(
    http: &reqwest::Client,
    access: &str,
    uid: String,
    nickname: String,
) -> (String, String) {
    let resp = http
        .get(format!("{RACCOON_AUTH_BASE}/user_info"))
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {access}"))
        .header("x-client-name", "@raccoon/office-desktop")
        .header("x-client-platform", "desktop-windows-x64")
        .header("x-client-version", "v1.1.0")
        .header("x-client-channel", "official")
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await;
    if let Ok(r) = resp {
        if let Ok(body) = r.json::<Value>().await {
            let data = body.get("data").filter(|d| d.is_object()).unwrap_or(&body);
            let u = pick_str(data, &["id", "user_id", "uid"]);
            let n = pick_str(data, &["name", "nickname", "office_org_name"]);
            return (
                if u.is_empty() { uid } else { u },
                if n.is_empty() { nickname } else { n },
            );
        }
    }
    (uid, nickname)
}

#[allow(clippy::too_many_arguments)]
async fn complete_trae(
    http: &reqwest::Client,
    params: &HashMap<String, String>,
    site: &str,
    _verifier: &str,
    machine_id: &str,
    device_id: &str,
    expected_state: &str,
) -> Result<Credential, String> {
    // 回调 URL 可能带 refreshToken，也可能把信息塞在 userInfo/userJwt 里。
    let mut refresh = params.get("refreshToken").cloned().unwrap_or_default();
    let mut uid = String::new();
    let mut nickname = String::new();
    if refresh.is_empty() {
        if let Some(user_jwt) = params.get("userJwt") {
            if let Some(v) = parse_json_param(user_jwt) {
                refresh = json_str(&v, "RefreshToken");
                if refresh.is_empty() {
                    refresh = json_str(&v, "Token");
                }
            }
        }
    }
    if let Some(user_info) = params.get("userInfo") {
        if let Some(v) = parse_json_param(user_info) {
            uid = json_str(&v, "uid");
            nickname = json_str(&v, "nickname");
            if nickname.is_empty() {
                nickname = json_str(&v, "ScreenName");
            }
        }
    }
    if refresh.is_empty() {
        return Err("回调缺少 refreshToken（请在登录完成后复制完整回调链接）".to_string());
    }
    let _ = expected_state;

    // ExchangeToken：refreshToken → access token
    let host = trae_oauth_host(site);
    let resp = http
        .post(format!("{host}/cloudide/api/v3/trae/oauth/ExchangeToken"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", "Trae/0.1.52")
        .json(&json!({
            "ClientID": "ono9krqynydwx5",
            "RefreshToken": refresh,
            "ClientSecret": "-",
            "UserID": ""
        }))
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("Trae ExchangeToken 请求失败: {e}"))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("Trae 换票响应非 JSON: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "Trae 换票失败 HTTP {status}: {}",
            body.to_string().chars().take(200).collect::<String>()
        ));
    }
    let result = body
        .get("Result")
        .or_else(|| body.get("result"))
        .cloned()
        .unwrap_or(Value::Null);
    let access = json_str(&result, "Token");
    let new_refresh = {
        let r = json_str(&result, "RefreshToken");
        if r.is_empty() {
            refresh.clone()
        } else {
            r
        }
    };
    if access.is_empty() {
        return Err("Trae 换票未返回 Token".to_string());
    }
    let expires_at = expires_at_from(&result);
    // user info
    let (uid2, nick2) = trae_user_info(http, host, &access).await;
    if uid.is_empty() {
        uid = uid2;
    }
    if nickname.is_empty() {
        nickname = nick2;
    }
    if uid.is_empty() {
        uid = uid_from_jwt(&access);
    }
    let mut extra = HashMap::new();
    if !machine_id.is_empty() {
        extra.insert("machine_id".to_string(), machine_id.to_string());
    }
    if !device_id.is_empty() {
        extra.insert("device_id".to_string(), device_id.to_string());
    }
    Ok(Credential {
        token: access,
        refresh_token: Some(new_refresh),
        expires_at,
        user_id: uid.clone(),
        nickname: if nickname.is_empty() {
            if uid.is_empty() {
                "Trae 账号".to_string()
            } else {
                uid
            }
        } else {
            nickname
        },
        extra_opts: extra,
    })
}

async fn trae_user_info(http: &reqwest::Client, host: &str, access: &str) -> (String, String) {
    let resp = http
        .post(format!("{host}/cloudide/api/v3/trae/GetUserInfo"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", "Trae/0.1.52")
        .header("x-cloudide-token", access)
        .header("Authorization", format!("Cloud-IDE-JWT {access}"))
        .json(&json!({"ReqSource": "IDE"}))
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await;
    if let Ok(r) = resp {
        if let Ok(body) = r.json::<Value>().await {
            let result = body
                .get("Result")
                .filter(|v| v.is_object())
                .unwrap_or(&body);
            return (json_str(result, "UserID"), json_str(result, "ScreenName"));
        }
    }
    (String::new(), String::new())
}

// ---------------------------------------------------------------------------
// 刷新（供 Catalog.ensure_credentials 调用）
// ---------------------------------------------------------------------------

/// 用 refresh_token 换新 access token。返回 (token, refresh_token, expires_at)。
pub async fn refresh(
    http: &reqwest::Client,
    provider: Provider,
    site: &str,
    account_token: &str,
    refresh_token: &str,
    opts: &HashMap<String, String>,
) -> Result<Credential, String> {
    match provider {
        Provider::WorkBuddy => refresh_workbuddy(http, site, account_token, refresh_token).await,
        Provider::Raccoon => refresh_raccoon(http, refresh_token).await,
        Provider::Trae => refresh_trae(http, site, refresh_token, opts).await,
        Provider::CodeArts => Err("CodeArts 走 STS 续期".to_string()),
    }
}

async fn refresh_workbuddy(
    http: &reqwest::Client,
    site: &str,
    access: &str,
    refresh_token: &str,
) -> Result<Credential, String> {
    let base = wb_base(site);
    let host = url_host(&base);
    let resp = http
        .post(format!("{base}/v2/plugin/auth/token/refresh"))
        .header("Authorization", format!("Bearer {access}"))
        .header("Accept", "application/json, text/plain, */*")
        .header("X-Refresh-Token", refresh_token)
        .header("X-Auth-Refresh-Source", "plugin")
        .header("X-Domain", &host)
        .json(&json!({}))
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("WorkBuddy 续期请求失败: {e}"))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("续期响应非 JSON: {e}"))?;
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err("refresh_token 已失效，请重新登录".to_string());
    }
    if !status.is_success() || body.get("code").and_then(|c| c.as_i64()) != Some(0) {
        return Err(format!(
            "WorkBuddy 续期失败: {}",
            body.to_string().chars().take(200).collect::<String>()
        ));
    }
    let data = body.get("data").cloned().unwrap_or(Value::Null);
    let token = data
        .get("accessToken")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if token.is_empty() {
        return Err("续期未返回 accessToken".to_string());
    }
    let new_refresh = data
        .get("refreshToken")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| refresh_token.to_string());
    Ok(Credential {
        token,
        refresh_token: Some(new_refresh),
        expires_at: expires_at_from(&data),
        ..Default::default()
    })
}

async fn refresh_raccoon(
    http: &reqwest::Client,
    refresh_token: &str,
) -> Result<Credential, String> {
    let resp = http
        .post(format!("{RACCOON_AUTH_BASE}/refresh"))
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .header("x-client-name", "@raccoon/office-desktop")
        .header("x-client-platform", "desktop-windows-x64")
        .header("x-client-version", "v1.1.0")
        .header("x-client-channel", "official")
        .json(&json!({ "refresh_token": refresh_token }))
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("小浣熊续期请求失败: {e}"))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("续期响应非 JSON: {e}"))?;
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err("refresh_token 已失效，请重新登录".to_string());
    }
    if !status.is_success() {
        return Err(format!(
            "小浣熊续期失败 HTTP {status}: {}",
            body.to_string().chars().take(200).collect::<String>()
        ));
    }
    let data = body.get("data").filter(|d| d.is_object()).unwrap_or(&body);
    let token = pick_str(data, &["access_token", "accessToken"]);
    if token.is_empty() {
        return Err("续期未返回 access_token".to_string());
    }
    let new_refresh = pick_str(data, &["refresh_token", "refreshToken"]);
    Ok(Credential {
        token,
        refresh_token: Some(if new_refresh.is_empty() {
            refresh_token.to_string()
        } else {
            new_refresh
        }),
        expires_at: expires_at_from(data),
        ..Default::default()
    })
}

async fn refresh_trae(
    http: &reqwest::Client,
    site: &str,
    refresh_token: &str,
    _opts: &HashMap<String, String>,
) -> Result<Credential, String> {
    let host = trae_oauth_host(site);
    let resp = http
        .post(format!("{host}/cloudide/api/v3/trae/oauth/ExchangeToken"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", "Trae/0.1.52")
        .json(&json!({
            "ClientID": "ono9krqynydwx5",
            "RefreshToken": refresh_token,
            "ClientSecret": "-",
            "UserID": ""
        }))
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("Trae 续期请求失败: {e}"))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("续期响应非 JSON: {e}"))?;
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err("refresh_token 已失效，请重新登录".to_string());
    }
    if !status.is_success() {
        return Err(format!(
            "Trae 续期失败 HTTP {status}: {}",
            body.to_string().chars().take(200).collect::<String>()
        ));
    }
    let result = body
        .get("Result")
        .or_else(|| body.get("result"))
        .cloned()
        .unwrap_or(Value::Null);
    let token = json_str(&result, "Token");
    if token.is_empty() {
        return Err("续期未返回 Token".to_string());
    }
    let new_refresh = {
        let r = json_str(&result, "RefreshToken");
        if r.is_empty() {
            refresh_token.to_string()
        } else {
            r
        }
    };
    Ok(Credential {
        token,
        refresh_token: Some(new_refresh),
        expires_at: expires_at_from(&result),
        ..Default::default()
    })
}

// ---------------------------------------------------------------------------
// 会话表 + 小工具
// ---------------------------------------------------------------------------

fn put_session(id: String, session: Session) {
    if let Ok(mut g) = sessions().lock() {
        let cutoff = now() - 900;
        g.retain(|_, s| s.created_at > cutoff);
        g.insert(id, session);
    }
}

fn set_error(id: &str, error: String) {
    if let Ok(mut g) = sessions().lock() {
        if let Some(s) = g.get_mut(id) {
            s.error = Some(error);
        }
    }
}

/// 会话所属 provider（找不到返回 None）。
pub fn session_provider(id: &str) -> Option<Provider> {
    sessions().lock().ok()?.get(id).map(|s| s.provider)
}

/// 会话站点（domestic/intl/cn）。
pub fn session_site(id: &str) -> Option<String> {
    sessions().lock().ok()?.get(id).map(|s| s.site.clone())
}

/// 该会话是否已落盘（避免 poll 与 callback 重复保存）。
pub fn session_saved(id: &str) -> bool {
    sessions()
        .lock()
        .ok()
        .and_then(|g| g.get(id).map(|s| s.saved))
        .unwrap_or(false)
}

/// 标记会话已落盘。
pub fn mark_saved(id: &str) {
    if let Ok(mut g) = sessions().lock() {
        if let Some(s) = g.get_mut(id) {
            s.saved = true;
        }
    }
}

fn url_host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

fn random_bytes(n: usize) -> Vec<u8> {
    use rand::RngCore;
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    buf
}

fn urlencode(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                url::form_urlencoded::byte_serialize(k.as_bytes()).collect::<String>(),
                url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn pick_str(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(|x| x.as_str()) {
            if !s.is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}

fn json_str(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

fn parse_json_param(raw: &str) -> Option<Value> {
    let decoded = urlencoding_decode(raw);
    for _ in 0..2 {
        if let Ok(v) = serde_json::from_str::<Value>(&decoded) {
            return Some(v);
        }
    }
    // 再尝试一次 URL 解码后解析
    serde_json::from_str::<Value>(raw).ok()
}

fn urlencoding_decode(raw: &str) -> String {
    url::form_urlencoded::parse(raw.as_bytes())
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn open_browser(url: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        let _ = url;
        false
    }
    #[cfg(not(target_os = "android"))]
    {
        #[cfg(windows)]
        let child = std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn();
        #[cfg(target_os = "macos")]
        let child = std::process::Command::new("open").arg(url).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let child = std::process::Command::new("xdg-open").arg(url).spawn();
        child.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urlencode_encodes_specials() {
        let q = urlencode(&[("redirect", "http://127.0.0.1:8787/x"), ("a", "b c")]);
        assert!(q.contains("redirect=http%3A%2F%2F127.0.0.1%3A8787%2Fx"));
        assert!(q.contains("a=b+c"));
    }

    #[test]
    fn expires_handles_ms_and_seconds() {
        assert_eq!(
            expires_at_from(&json!({"expires_at": 1_800_000_000_000i64})),
            1_800_000_000
        );
        assert_eq!(
            expires_at_from(&json!({"TokenExpireAt": 1_800_000_000i64})),
            1_800_000_000
        );
        assert!(expires_at_from(&json!({"expires_in": 3600})) > now());
    }

    #[test]
    fn start_raccoon_builds_authorize_url() {
        let info = start_raccoon("domestic", "http://127.0.0.1:8787");
        assert!(info
            .auth_url
            .starts_with("https://xiaohuanxiong.com/code/authorize?"));
        assert!(info.auth_url.contains("state="));
        assert_eq!(info.flow, Flow::Callback);
    }

    #[tokio::test]
    async fn start_trae_builds_pkce_url() {
        let http = reqwest::Client::new();
        let info = start_trae(&http, "cn", "http://127.0.0.1:8787")
            .await
            .unwrap();
        assert!(info
            .auth_url
            .starts_with("https://www.trae.cn/authorization?"));
        assert!(info.auth_url.contains("code_challenge="));
        assert!(info.auth_url.contains("code_challenge_method=S256"));
        assert_eq!(info.flow, Flow::Callback);
    }
}
