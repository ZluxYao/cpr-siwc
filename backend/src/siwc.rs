//! Sign in with ChatGPT (SIWC) OAuth 动态注册、回调解析、JWKS 验签、单飞刷新与资格验证

use crate::{
    crypto::{SecretBox, extract_jwt_kid, pkce_s256, random_base64url, verify_rs256_id_token},
    host::{auth_runtime, fault, now_ms, now_secs},
    store::{
        AUTH_SESSION_TTL_MS, Eligibility, PluginSettings, RefreshLocks, SiwcTokens,
        StoredAuthSession, StoredSiwcSlot, get_slot, put_auth_session, put_slot, take_auth_session,
    },
};
use chrono::DateTime;
use gateway_plugin_sdk::{
    PluginFault,
    call::host::{AccountHttpRequest, HttpRequest},
    client::HostClient,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::RwLock;
use url::Url;
use uuid::Uuid;

pub const SIWC_AUTHORIZE_URL: &str = "https://auth.openai.com/api/accounts/authorize";
pub const SIWC_TOKEN_URL: &str = "https://auth.openai.com/api/accounts/oauth/token";
pub const SIWC_JWKS_URL: &str = "https://auth.openai.com/.well-known/jwks.json";
pub const SIWC_RESOURCE: &str = "https://api.openai.com/v1";
pub const SIWC_RESPONSES_URL: &str = "https://api.openai.com/v1/responses";
pub const SIWC_REDIRECT_URI: &str = "http://127.0.0.1:1455/auth/callback";
pub const SIWC_DYNAMIC_CLIENT_ID: &str = "dynamic_agent_client";
pub const SIWC_DIRECT_SCOPE: &str = "chatgpt.tokens.use.direct";
pub const SIWC_SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub const SIWC_NOT_ELIGIBLE_CODE: &str = "subscription_sharing_user_not_eligible";

const JWKS_TTL_MS: u64 = 60 * 60 * 1000;
const MAX_HTTP_BODY: usize = 512 * 1024;

#[derive(Default)]
pub struct JwksCache {
    inner: RwLock<Option<(Vec<u8>, u64)>>,
}

impl JwksCache {
    pub async fn get(
        &self,
        host: &HostClient,
        account_id: &str,
        credential_revision: u64,
        force_refresh: bool,
    ) -> Result<Vec<u8>, PluginFault> {
        let now = now_ms();
        if !force_refresh {
            let guard = self.inner.read().await;
            if let Some((bytes, fetched_at)) = guard.as_ref()
                && now.saturating_sub(*fetched_at) < JWKS_TTL_MS
            {
                return Ok(bytes.clone());
            }
        }
        let mut resp = host
            .account_http(
                AccountHttpRequest {
                    account_id: account_id.to_owned(),
                    credential_revision,
                    request: HttpRequest {
                        method: "GET".into(),
                        url: SIWC_JWKS_URL.into(),
                        headers: vec![("accept".into(), b"application/json".to_vec())],
                    },
                },
                vec![],
            )
            .await?;
        let body = read_all_bounded(&mut resp.body, MAX_HTTP_BODY).await?;
        if !(200..300).contains(&resp.status) {
            return Err(fault(format!(
                "拉取 OpenAI JWKS 失败（HTTP {}）",
                resp.status
            )));
        }
        let mut guard = self.inner.write().await;
        *guard = Some((body.clone(), now));
        Ok(body)
    }
}

pub async fn read_all_bounded(
    body: &mut gateway_plugin_sdk::client::HostHttpBody,
    limit: usize,
) -> Result<Vec<u8>, PluginFault> {
    let mut buf = Vec::new();
    while let Some(chunk) = body.read().await? {
        if buf.len() + chunk.len() > limit {
            let _ = body.close().await;
            return Err(fault("上游响应体超过安全上限"));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

pub fn valid_issued_client_id(id: &str) -> bool {
    let trimmed = id.trim();
    !trimmed.is_empty()
        && trimmed != SIWC_DYNAMIC_CLIENT_ID
        && trimmed.len() <= 200
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

#[allow(clippy::too_many_arguments)]
pub fn build_authorization_url(
    state: &str,
    nonce: &str,
    code_challenge: &str,
    host_id: &str,
    client_id: Option<&str>,
    agent_name: Option<&str>,
    id_token_hint: Option<&str>,
    login_hint: Option<&str>,
) -> Result<String, String> {
    let mut url = Url::parse(SIWC_AUTHORIZE_URL).map_err(|_| "SIWC 授权地址无效".to_owned())?;
    let active_client = client_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(SIWC_DYNAMIC_CLIENT_ID);
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("client_id", active_client);
        q.append_pair("response_type", "code");
        q.append_pair("redirect_uri", SIWC_REDIRECT_URI);
        q.append_pair("resource", SIWC_RESOURCE);
        q.append_pair("scope", SIWC_SCOPES);
        q.append_pair("ext_agent_host_id", host_id);
        q.append_pair("state", state);
        q.append_pair("nonce", nonce);
        q.append_pair("code_challenge", code_challenge);
        q.append_pair("code_challenge_method", "S256");
        if active_client == SIWC_DYNAMIC_CLIENT_ID {
            let name = agent_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("CPR-SIWC");
            q.append_pair("agent_name_hint", name);
        } else if let Some(hint) = id_token_hint.map(str::trim).filter(|s| !s.is_empty()) {
            q.append_pair("id_token_hint", hint);
        }
        if let Some(email) = login_hint.map(str::trim).filter(|s| !s.is_empty()) {
            q.append_pair("login_hint", email);
        }
    }
    Ok(url.into())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCallback {
    pub code: String,
    pub client_id: String,
}

pub fn parse_callback_url(
    raw: &str,
    expected_state: &str,
    previous_client_id: Option<&str>,
) -> Result<ParsedCallback, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 16 * 1024 {
        return Err("请粘贴完整的回调 URL（以 http://127.0.0.1:1455/auth/callback? 开头）".into());
    }
    let url = Url::parse(trimmed).map_err(|_| "回调地址不是有效的 URL".to_owned())?;
    if &url[..url::Position::AfterPath] != SIWC_REDIRECT_URI || url.fragment().is_some() {
        return Err(format!(
            "回调地址必须严格匹配 {SIWC_REDIRECT_URI} 且不能包含 #fragment"
        ));
    }
    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    let mut client_id: Option<String> = None;
    let mut err_code: Option<String> = None;
    let mut err_desc: Option<String> = None;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "error" => err_code = Some(v.into_owned()),
            "error_description" => err_desc = Some(v.into_owned()),
            "code" => {
                if code.is_some() {
                    return Err("回调 URL 包含重复的 code 参数".into());
                }
                code = Some(v.into_owned());
            }
            "state" => {
                if state.is_some() {
                    return Err("回调 URL 包含重复的 state 参数".into());
                }
                state = Some(v.into_owned());
            }
            "client_id" => {
                if client_id.is_some() {
                    return Err("回调 URL 包含重复的 client_id 参数".into());
                }
                client_id = Some(v.into_owned());
            }
            _ => {}
        }
    }
    if let Some(ec) = err_code {
        return Err(match err_desc {
            Some(desc) if !desc.trim().is_empty() => format!("OpenAI 拒绝了授权（{ec}）：{desc}"),
            _ => format!("OpenAI 拒绝了授权（{ec}）"),
        });
    }
    if state.as_deref() != Some(expected_state) {
        return Err("回调 state 不匹配，请确认粘贴的是本次生成的授权链接所对应的回调".into());
    }
    let code = code
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "回调 URL 缺少 code 参数".to_owned())?;
    let resolved_client_id = client_id
        .as_deref()
        .or(previous_client_id)
        .filter(|id| valid_issued_client_id(id))
        .ok_or_else(|| "回调 URL 缺少有效的动态签发 client_id".to_owned())?;
    if let Some(prev) = previous_client_id
        && prev != resolved_client_id
    {
        return Err("重授权回调返回的 client_id 与已绑定记录不一致".into());
    }
    Ok(ParsedCallback {
        code,
        client_id: resolved_client_id.to_owned(),
    })
}

#[derive(Deserialize)]
struct TokenEndpointResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    token_type: String,
    expires_in: i64,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    earliest_refresh_at: Option<Value>,
}

fn parse_earliest_refresh_ms(raw: Option<&Value>) -> Option<u64> {
    let val = raw?;
    if let Some(ts) = val.as_i64() {
        if ts > 1_000_000_000_000 {
            return u64::try_from(ts).ok();
        }
        return u64::try_from(ts).ok().map(|s| s.saturating_mul(1000));
    }
    val.as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .and_then(|dt| u64::try_from(dt.timestamp_millis()).ok())
}

fn parse_scopes(scope_str: Option<&str>, fallback: &[String]) -> Vec<String> {
    match scope_str {
        Some(s) if !s.trim().is_empty() => s.split_whitespace().map(str::to_owned).collect(),
        _ => fallback.to_vec(),
    }
}

fn scope_allows_direct(scopes: &[String]) -> bool {
    scopes.iter().any(|s| s == SIWC_DIRECT_SCOPE)
}

fn form_encode(pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        ser.append_pair(k, v);
    }
    ser.finish().into_bytes()
}

pub fn user_agent_for(agent_name: &str) -> String {
    let clean = agent_name.trim();
    let name = if clean.is_empty() { "CPR-SIWC" } else { clean };
    format!(
        "{name} ({}; {})",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginAuthResult {
    pub session_id: String,
    pub authorize_url: String,
    pub is_reauth: bool,
    pub agent_name: String,
    pub expires_at_ms: u64,
}

/// 生成单个 OpenAI OAuth 账号的 SIWC 绑定/重授权 URL
pub async fn begin_authorization(
    host: &HostClient,
    secret_box: &SecretBox,
    settings: &PluginSettings,
    account_id: &str,
    custom_agent_name: Option<&str>,
    force_new_registration: bool,
) -> Result<BeginAuthResult, PluginFault> {
    let runtime = auth_runtime(host, account_id).await?;
    if !runtime.provider_id.eq_ignore_ascii_case("openai")
        || !runtime.authentication_kind.eq_ignore_ascii_case("oauth")
    {
        return Err(fault("SIWC 双授权仅支持挂载到 OpenAI OAuth 账号"));
    }

    let existing = get_slot(host, account_id).await?.map(|(s, _)| s);
    let (host_id, previous_client_id, id_token_hint, agent_name) = match existing {
        Some(slot) if !force_new_registration => {
            let id_hint = slot
                .decrypt_tokens(secret_box)
                .ok()
                .and_then(|t| t.id_token);
            let name = custom_agent_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&slot.agent_name)
                .to_owned();
            (slot.host_id, Some(slot.client_id), id_hint, name)
        }
        _ => {
            let name = custom_agent_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&settings.default_agent_name)
                .to_owned();
            (format!("urn:uuid:{}", Uuid::new_v4()), None, None, name)
        }
    };

    let state = random_base64url(32).map_err(fault)?;
    let nonce = random_base64url(32).map_err(fault)?;
    let verifier = random_base64url(32).map_err(fault)?;
    let challenge = pkce_s256(&verifier);
    let session_id = Uuid::new_v4().to_string();
    let now = now_ms();
    let expires_at_ms = now + AUTH_SESSION_TTL_MS;

    let authorize_url = build_authorization_url(
        &state,
        &nonce,
        &challenge,
        &host_id,
        previous_client_id.as_deref(),
        Some(&agent_name),
        id_token_hint.as_deref(),
        runtime.email.as_deref(),
    )
    .map_err(fault)?;

    let verifier_enc = secret_box
        .encrypt(&session_id, verifier.as_bytes())
        .map_err(fault)?;
    put_auth_session(
        host,
        &StoredAuthSession {
            session_id: session_id.clone(),
            account_id: account_id.to_owned(),
            agent_name: agent_name.clone(),
            host_id,
            previous_client_id: previous_client_id.clone(),
            state,
            nonce,
            verifier_enc,
            created_at_ms: now,
            expires_at_ms,
        },
    )
    .await?;

    Ok(BeginAuthResult {
        session_id,
        authorize_url,
        is_reauth: previous_client_id.is_some(),
        agent_name,
        expires_at_ms,
    })
}

async fn verify_id_token_with_cache(
    host: &HostClient,
    jwks_cache: &JwksCache,
    account_id: &str,
    credential_revision: u64,
    id_token: &str,
    client_id: &str,
    expected_nonce: Option<&str>,
) -> Result<crate::crypto::VerifiedIdentity, PluginFault> {
    let jwks = jwks_cache
        .get(host, account_id, credential_revision, false)
        .await?;
    match verify_rs256_id_token(id_token, client_id, expected_nonce, &jwks, now_secs()) {
        Ok(id) => Ok(id),
        Err(first_err) => {
            if extract_jwt_kid(id_token).is_some() {
                let fresh = jwks_cache
                    .get(host, account_id, credential_revision, true)
                    .await?;
                verify_rs256_id_token(id_token, client_id, expected_nonce, &fresh, now_secs())
                    .map_err(fault)
            } else {
                Err(fault(first_err))
            }
        }
    }
}

/// 完成回调兑换，写入加密 SIWC 槽位（默认 `enabled = false`、`eligibility = Unverified`，等待资格验证）
pub async fn complete_authorization(
    host: &HostClient,
    secret_box: &SecretBox,
    jwks_cache: &JwksCache,
    settings: &PluginSettings,
    session_id: &str,
    callback_url: &str,
) -> Result<StoredSiwcSlot, PluginFault> {
    let session = take_auth_session(host, session_id).await?;
    let parsed = parse_callback_url(
        callback_url,
        &session.state,
        session.previous_client_id.as_deref(),
    )
    .map_err(fault)?;
    let verifier_bytes = secret_box
        .decrypt(&session.session_id, &session.verifier_enc)
        .map_err(fault)?;
    let verifier =
        String::from_utf8(verifier_bytes).map_err(|_| fault("PKCE verifier 解码失败"))?;

    let runtime = auth_runtime(host, &session.account_id).await?;
    if !runtime.enabled {
        return Err(fault(
            "该 OpenAI 账号在 CPR 中处于停用状态，宿主不允许借用停用账号的出口代理发起网络请求；请先在 CPR 启用该账号后再完成 SIWC 绑定",
        ));
    }

    // 在消耗一次性授权码前先预热 JWKS，避免 JWKS 网络故障白白浪费授权码
    let _ = jwks_cache
        .get(
            host,
            &session.account_id,
            runtime.credential_revision,
            false,
        )
        .await?;

    let form = form_encode(&[
        ("grant_type", "authorization_code"),
        ("client_id", &parsed.client_id),
        ("code", &parsed.code),
        ("code_verifier", &verifier),
        ("redirect_uri", SIWC_REDIRECT_URI),
        ("resource", SIWC_RESOURCE),
    ]);

    let mut resp = host
        .account_http(
            AccountHttpRequest {
                account_id: session.account_id.clone(),
                credential_revision: runtime.credential_revision,
                request: HttpRequest {
                    method: "POST".into(),
                    url: SIWC_TOKEN_URL.into(),
                    headers: vec![
                        (
                            "content-type".into(),
                            b"application/x-www-form-urlencoded".to_vec(),
                        ),
                        ("accept".into(), b"application/json".to_vec()),
                        (
                            "user-agent".into(),
                            user_agent_for(&session.agent_name).into_bytes(),
                        ),
                    ],
                },
            },
            form,
        )
        .await?;
    let body = read_all_bounded(&mut resp.body, MAX_HTTP_BODY).await?;
    if !(200..300).contains(&resp.status) {
        let detail = extract_oauth_error(&body);
        return Err(fault(format!(
            "SIWC 令牌兑换失败（HTTP {}）：{detail}",
            resp.status
        )));
    }
    let token: TokenEndpointResponse =
        serde_json::from_slice(&body).map_err(|_| fault("SIWC 令牌响应解析失败"))?;
    if !token.token_type.eq_ignore_ascii_case("bearer") || token.expires_in <= 0 {
        return Err(fault("SIWC 令牌类型或有效期无效"));
    }
    let refresh_token = token
        .refresh_token
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| fault("SIWC 授权未返回 refresh_token，无法长期续期"))?;
    let id_token = token
        .id_token
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| fault("SIWC 授权未返回 id_token"))?;
    let scopes = parse_scopes(token.scope.as_deref(), &[]);
    if !scope_allows_direct(&scopes) {
        return Err(fault(
            "本次授权未包含 chatgpt.tokens.use.direct 权限，请确认账号已允许共享订阅额度",
        ));
    }

    let identity = verify_id_token_with_cache(
        host,
        jwks_cache,
        &session.account_id,
        runtime.credential_revision,
        &id_token,
        &parsed.client_id,
        Some(&session.nonce),
    )
    .await?;

    let existing = get_slot(host, &session.account_id).await?;
    let prev_ver = existing.as_ref().map(|(_, v)| *v);
    let now = now_ms();
    let expires_at_ms = now.saturating_add((token.expires_in as u64).saturating_mul(1000));
    let earliest_refresh_at_ms = parse_earliest_refresh_ms(token.earliest_refresh_at.as_ref());
    let short_floor = if (token.expires_in as u64) < settings.refresh_lead_seconds.saturating_mul(2)
    {
        Some(now.saturating_add(((token.expires_in as u64) / 2).max(60).saturating_mul(1000)))
    } else {
        None
    };
    let next_refresh_after_ms = match (earliest_refresh_at_ms, short_floor) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };

    let tokens = SiwcTokens {
        access_token: token.access_token,
        refresh_token,
        id_token: Some(id_token),
    };
    let tokens_json = serde_json::to_vec(&tokens).map_err(|_| fault("编码令牌失败"))?;
    let tokens_enc = secret_box
        .encrypt(&session.account_id, &tokens_json)
        .map_err(fault)?;

    // 绑定/重授权后默认保持关闭（enabled=false）与待验证（Unverified），避免未经资格验证直接放量触发 403
    let slot = StoredSiwcSlot {
        account_id: session.account_id.clone(),
        enabled: false,
        eligibility: Eligibility::Unverified,
        eligibility_error: None,
        checked_at_ms: None,
        agent_name: session.agent_name,
        host_id: session.host_id,
        client_id: parsed.client_id,
        subject: identity.subject,
        email: identity.email.or(runtime.email),
        workspace_id: identity.workspace_id,
        scopes,
        expires_at_ms,
        earliest_refresh_at_ms,
        next_refresh_after_ms,
        last_refresh_at_ms: Some(now),
        consecutive_refresh_failures: 0,
        last_refresh_error: None,
        updated_at_ms: now,
        tokens_enc,
    };
    put_slot(host, &slot, prev_ver).await?;
    Ok(slot)
}

/// 按账号单飞加锁刷新 SIWC Token；严格遵守 `earliest_refresh_at` 与短租约比例退避（防刷爆/撞死一次性 refresh_token）
#[allow(clippy::too_many_arguments)]
pub async fn ensure_fresh_access_token(
    host: &HostClient,
    secret_box: &SecretBox,
    jwks_cache: &JwksCache,
    refresh_locks: &RefreshLocks,
    settings: &PluginSettings,
    account_id: &str,
    credential_revision: u64,
    force: bool,
) -> Result<(StoredSiwcSlot, SiwcTokens), PluginFault> {
    let lead_ms = settings.refresh_lead_seconds.saturating_mul(1000);
    if !force {
        let Some((slot, _)) = get_slot(host, account_id).await? else {
            return Err(fault("该账号尚未绑定 SIWC 凭据"));
        };
        let now = now_ms();
        let needs_refresh = slot.expires_at_ms <= now.saturating_add(lead_ms);
        let deferred = slot.next_refresh_after_ms.is_some_and(|t| t > now)
            && slot.expires_at_ms > now.saturating_add(30_000);
        if !needs_refresh || deferred {
            let tokens = slot.decrypt_tokens(secret_box)?;
            return Ok((slot, tokens));
        }
    }

    let lock = refresh_locks.for_account(account_id).await;
    let _guard = lock.lock().await;

    // 拿到单飞锁后再重读一次，若前一个并发请求已刷新成功则直接复用
    let Some((mut slot, ver)) = get_slot(host, account_id).await? else {
        return Err(fault("该账号尚未绑定 SIWC 凭据"));
    };
    let now = now_ms();
    if !force {
        let needs_refresh = slot.expires_at_ms <= now.saturating_add(lead_ms);
        let deferred = slot.next_refresh_after_ms.is_some_and(|t| t > now)
            && slot.expires_at_ms > now.saturating_add(30_000);
        if !needs_refresh || deferred {
            let tokens = slot.decrypt_tokens(secret_box)?;
            return Ok((slot, tokens));
        }
    }
    if slot.earliest_refresh_at_ms.is_some_and(|t| t > now) && !force {
        let tokens = slot.decrypt_tokens(secret_box)?;
        return Ok((slot, tokens));
    }

    let old_tokens = slot.decrypt_tokens(secret_box)?;
    // 在轮换一次性 refresh_token 前先预热 JWKS，避免 JWKS 临时失败导致新 RT 未保存而旧 RT 已作废
    let _ = jwks_cache
        .get(host, account_id, credential_revision, false)
        .await?;
    let form = form_encode(&[
        ("grant_type", "refresh_token"),
        ("client_id", &slot.client_id),
        ("refresh_token", &old_tokens.refresh_token),
        ("resource", SIWC_RESOURCE),
    ]);
    let mut resp = host
        .account_http(
            AccountHttpRequest {
                account_id: account_id.to_owned(),
                credential_revision,
                request: HttpRequest {
                    method: "POST".into(),
                    url: SIWC_TOKEN_URL.into(),
                    headers: vec![
                        (
                            "content-type".into(),
                            b"application/x-www-form-urlencoded".to_vec(),
                        ),
                        ("accept".into(), b"application/json".to_vec()),
                        (
                            "user-agent".into(),
                            user_agent_for(&slot.agent_name).into_bytes(),
                        ),
                    ],
                },
            },
            form,
        )
        .await?;
    let body = read_all_bounded(&mut resp.body, MAX_HTTP_BODY).await?;
    if !(200..300).contains(&resp.status) {
        let detail = extract_oauth_error(&body);
        slot.consecutive_refresh_failures = slot.consecutive_refresh_failures.saturating_add(1);
        slot.last_refresh_error = Some(format!("HTTP {}：{detail}", resp.status));
        slot.updated_at_ms = now_ms();
        let _ = put_slot(host, &slot, Some(ver)).await;
        return Err(fault(format!(
            "SIWC 令牌刷新失败（HTTP {}）：{detail}",
            resp.status
        )));
    }
    let token: TokenEndpointResponse =
        serde_json::from_slice(&body).map_err(|_| fault("SIWC 刷新响应格式无效"))?;
    if !token.token_type.eq_ignore_ascii_case("bearer") || token.expires_in <= 0 {
        return Err(fault("SIWC 刷新返回的令牌类型或有效期无效"));
    }
    let next_scopes = parse_scopes(token.scope.as_deref(), &slot.scopes);
    if !scope_allows_direct(&next_scopes) {
        return Err(fault(
            "SIWC 刷新后的令牌不再包含 chatgpt.tokens.use.direct 权限",
        ));
    }
    if let Some(ref id_tok) = token.id_token {
        let identity = verify_id_token_with_cache(
            host,
            jwks_cache,
            account_id,
            credential_revision,
            id_tok,
            &slot.client_id,
            None,
        )
        .await?;
        if identity.subject != slot.subject {
            return Err(fault("SIWC 刷新返回的账号主体 sub 与原绑定不一致"));
        }
        if identity.email.is_some() {
            slot.email = identity.email;
        }
    }

    let finish_now = now_ms();
    let new_expires = finish_now.saturating_add((token.expires_in as u64).saturating_mul(1000));
    let earliest = parse_earliest_refresh_ms(token.earliest_refresh_at.as_ref());
    // 极短租约或未能延展有效期时按半周期退避（CLIProxyAPI 9116817 经验）
    let short_floor = if (token.expires_in as u64) < settings.refresh_lead_seconds.saturating_mul(2)
        || new_expires <= slot.expires_at_ms
    {
        Some(
            finish_now.saturating_add(((token.expires_in as u64) / 2).max(60).saturating_mul(1000)),
        )
    } else {
        None
    };

    let next_tokens = SiwcTokens {
        access_token: token.access_token,
        refresh_token: token
            .refresh_token
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(old_tokens.refresh_token),
        id_token: token.id_token.or(old_tokens.id_token),
    };
    let tokens_json = serde_json::to_vec(&next_tokens).map_err(|_| fault("编码刷新令牌失败"))?;
    slot.tokens_enc = secret_box
        .encrypt(account_id, &tokens_json)
        .map_err(fault)?;
    slot.scopes = next_scopes;
    slot.expires_at_ms = new_expires;
    slot.earliest_refresh_at_ms = earliest;
    slot.next_refresh_after_ms = match (earliest, short_floor) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    slot.last_refresh_at_ms = Some(finish_now);
    slot.consecutive_refresh_failures = 0;
    slot.last_refresh_error = None;
    slot.updated_at_ms = finish_now;
    put_slot(host, &slot, Some(ver)).await?;
    Ok((slot, next_tokens))
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyEligibilityResult {
    pub eligibility: Eligibility,
    pub status_code: u16,
    pub message: String,
    pub slot: crate::store::SiwcSlotPublicView,
}

/// 发起一次极轻量 SIWC 资格验证请求，确认账号能否通过 `https://api.openai.com/v1/responses`（非 403 且流内无拒绝错误）
pub async fn verify_eligibility(
    host: &HostClient,
    secret_box: &SecretBox,
    jwks_cache: &JwksCache,
    refresh_locks: &RefreshLocks,
    settings: &PluginSettings,
    account_id: &str,
    model_override: Option<&str>,
) -> Result<VerifyEligibilityResult, PluginFault> {
    let runtime = auth_runtime(host, account_id).await?;
    if !runtime.enabled {
        return Err(fault(
            "该 OpenAI 账号在 CPR 中处于停用状态，请先在 CPR 启用该账号后再验证 SIWC 资格",
        ));
    }
    let (mut slot, mut tokens) = ensure_fresh_access_token(
        host,
        secret_box,
        jwks_cache,
        refresh_locks,
        settings,
        account_id,
        runtime.credential_revision,
        false,
    )
    .await?;

    let model = model_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&settings.verify_model);
    let body = serde_json::to_vec(&json!({
        "model": model,
        "input": [{ "type": "message", "role": "user", "content": "Reply with OK." }],
        "store": false,
        "stream": true,
    }))
    .unwrap();

    let mut resp = {
        let mut attempt = 0u8;
        loop {
            let mut r = host
                .account_http(
                    AccountHttpRequest {
                        account_id: account_id.to_owned(),
                        credential_revision: runtime.credential_revision,
                        request: HttpRequest {
                            method: "POST".into(),
                            url: SIWC_RESPONSES_URL.into(),
                            headers: vec![
                                (
                                    "authorization".into(),
                                    format!("Bearer {}", tokens.access_token).into_bytes(),
                                ),
                                ("content-type".into(), b"application/json".to_vec()),
                                ("accept".into(), b"text/event-stream".to_vec()),
                                (
                                    "user-agent".into(),
                                    user_agent_for(&slot.agent_name).into_bytes(),
                                ),
                                (
                                    "x-client-request-id".into(),
                                    Uuid::new_v4().to_string().into_bytes(),
                                ),
                            ],
                        },
                    },
                    body.clone(),
                )
                .await?;
            if r.status == 401 && attempt == 0 {
                let _ = r.body.close().await;
                attempt = 1;
                let (next_slot, next_tokens) = ensure_fresh_access_token(
                    host,
                    secret_box,
                    jwks_cache,
                    refresh_locks,
                    settings,
                    account_id,
                    runtime.credential_revision,
                    true,
                )
                .await?;
                slot = next_slot;
                tokens = next_tokens;
                continue;
            }
            break r;
        }
    };

    let status = resp.status;
    let now = now_ms();
    let (_, ver) = get_slot(host, account_id)
        .await?
        .ok_or_else(|| fault("SIWC 账号槽位不存在"))?;

    if (200..300).contains(&status) {
        // 增量读取 SSE 直到收到首个文本输出或完成事件即提前关闭，防止漏掉 200 流内 response.failed / error
        let mut parser = crate::gateway::SseFrameParser::default();
        let mut read_bytes = 0usize;
        let mut stream_err: Option<(bool, String)> = None;
        let mut saw_positive = false;
        while read_bytes < 64 * 1024 {
            let Some(chunk) = resp.body.read().await? else {
                break;
            };
            read_bytes += chunk.len();
            for frame in parser.push(&chunk) {
                if frame.data.trim() == "[DONE]" {
                    saw_positive = true;
                    break;
                }
                if let Ok(v) = serde_json::from_str::<Value>(&frame.data) {
                    let ev = frame
                        .event
                        .as_deref()
                        .or_else(|| v["type"].as_str())
                        .unwrap_or_default();
                    if ev == "error" || ev == "response.failed" {
                        let err_obj = if ev == "response.failed" {
                            &v["response"]["error"]
                        } else if v["error"].is_object() {
                            &v["error"]
                        } else {
                            &v
                        };
                        let code = err_obj["code"]
                            .as_str()
                            .or_else(|| err_obj["type"].as_str())
                            .unwrap_or_default();
                        let msg = err_obj["message"]
                            .as_str()
                            .unwrap_or("上游流返回失败事件")
                            .to_owned();
                        let is_ineligible = is_siwc_eligibility_error_obj(err_obj, None);
                        stream_err = Some((is_ineligible, format!("{code}：{msg}")));
                        break;
                    }
                    if matches!(
                        ev,
                        "response.output_text.delta"
                            | "response.reasoning_summary_text.delta"
                            | "response.completed"
                    ) {
                        saw_positive = true;
                        break;
                    }
                }
            }
            if stream_err.is_some() || saw_positive {
                break;
            }
        }
        let _ = resp.body.close().await;

        if let Some((is_ineligible, detail)) = stream_err {
            if is_ineligible {
                slot.eligibility = Eligibility::Ineligible;
                slot.eligibility_error = Some(format!("{SIWC_NOT_ELIGIBLE_CODE}：{detail}"));
                slot.enabled = false;
            } else {
                slot.eligibility_error = Some(format!("流内错误：{detail}"));
            }
            slot.checked_at_ms = Some(now);
            slot.updated_at_ms = now;
            put_slot(host, &slot, Some(ver)).await?;
            return Ok(VerifyEligibilityResult {
                eligibility: slot.eligibility,
                status_code: status,
                message: slot.eligibility_error.clone().unwrap_or(detail),
                slot: slot.public_view(),
            });
        }
        slot.eligibility = Eligibility::Verified;
        slot.eligibility_error = None;
        slot.checked_at_ms = Some(now);
        slot.updated_at_ms = now;
        put_slot(host, &slot, Some(ver)).await?;
        return Ok(VerifyEligibilityResult {
            eligibility: Eligibility::Verified,
            status_code: status,
            message: format!("验证通过（HTTP {status}，模型 {model}），现在可以开启该号 SIWC 通道"),
            slot: slot.public_view(),
        });
    }

    let err_body = read_all_bounded(&mut resp.body, 64 * 1024)
        .await
        .unwrap_or_default();
    let (_code, detail) = extract_api_error(&err_body);
    let is_ineligible = is_siwc_eligibility_rejection(Some(status), &err_body);

    if is_ineligible {
        slot.eligibility = Eligibility::Ineligible;
        slot.eligibility_error = Some(format!(
            "HTTP {status} · {SIWC_NOT_ELIGIBLE_CODE}：{detail}"
        ));
        slot.enabled = false;
    } else {
        slot.eligibility_error = Some(format!("HTTP {status}：{detail}"));
    }
    slot.checked_at_ms = Some(now);
    slot.updated_at_ms = now;
    put_slot(host, &slot, Some(ver)).await?;

    Ok(VerifyEligibilityResult {
        eligibility: slot.eligibility,
        status_code: status,
        message: slot
            .eligibility_error
            .clone()
            .unwrap_or_else(|| format!("验证失败（HTTP {status}）")),
        slot: slot.public_view(),
    })
}

pub fn extract_oauth_error(body: &[u8]) -> String {
    if let Ok(v) = serde_json::from_slice::<Value>(body) {
        let code = v["error"]
            .as_str()
            .or_else(|| v["error"]["code"].as_str())
            .unwrap_or_default();
        let desc = v["error_description"]
            .as_str()
            .or_else(|| v["error"]["message"].as_str())
            .or_else(|| v["message"].as_str())
            .unwrap_or_default();
        if !code.is_empty() && !desc.is_empty() {
            return format!("{code}：{desc}");
        }
        if !desc.is_empty() {
            return desc.to_owned();
        }
        if !code.is_empty() {
            return code.to_owned();
        }
    }
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        "上游未返回错误详情".into()
    } else {
        trimmed.chars().take(240).collect()
    }
}

/// 严格依据结构化错误对象（含 `upstream_error` 与 403 精确旧文案）判断 SIWC 资格拒绝，避免回显正文误判
pub fn is_siwc_eligibility_error_obj(err_obj: &Value, status: Option<u16>) -> bool {
    let matches_code = [
        err_obj["code"].as_str(),
        err_obj["type"].as_str(),
        err_obj["upstream_error"]["code"].as_str(),
        err_obj["upstream_error"]["type"].as_str(),
    ]
    .into_iter()
    .flatten()
    .any(|v| v == SIWC_NOT_ELIGIBLE_CODE);
    if matches_code {
        return true;
    }
    status == Some(403)
        && err_obj["message"].as_str().is_some_and(|m| {
            m.trim()
                .eq_ignore_ascii_case("User is not eligible for subscription sharing.")
        })
}

pub fn is_siwc_eligibility_rejection(status: Option<u16>, body: &[u8]) -> bool {
    if let Some(code) = status
        && !matches!(code, 403 | 502)
    {
        return false;
    }
    let Ok(v) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    let err_obj = if v["error"].is_object() {
        &v["error"]
    } else {
        &v
    };
    is_siwc_eligibility_error_obj(err_obj, status)
}

pub fn extract_api_error(body: &[u8]) -> (Option<String>, String) {
    if let Ok(v) = serde_json::from_slice::<Value>(body) {
        let err = &v["error"];
        let code = err["code"]
            .as_str()
            .or_else(|| err["type"].as_str())
            .or_else(|| v["code"].as_str())
            .map(str::to_owned);
        let msg = err["message"]
            .as_str()
            .or_else(|| v["message"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| extract_oauth_error(body));
        return (code, msg);
    }
    (None, extract_oauth_error(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_initial_and_reauth_urls_distinctly() {
        let u1 = build_authorization_url(
            "st1",
            "nc1",
            "ch1",
            "urn:uuid:00000000-0000-4000-8000-000000000001",
            None,
            Some("MyAgent"),
            None,
            Some("user@example.com"),
        )
        .unwrap();
        assert!(u1.contains("client_id=dynamic_agent_client"));
        assert!(u1.contains("agent_name_hint=MyAgent"));
        assert!(u1.contains("login_hint=user%40example.com"));
        assert!(!u1.contains("id_token_hint="));

        let u2 = build_authorization_url(
            "st2",
            "nc2",
            "ch2",
            "urn:uuid:00000000-0000-4000-8000-000000000001",
            Some("oaiapp_issued_1"),
            Some("MyAgent"),
            Some("idtok123"),
            Some("user@example.com"),
        )
        .unwrap();
        assert!(u2.contains("client_id=oaiapp_issued_1"));
        assert!(!u2.contains("agent_name_hint="));
        assert!(u2.contains("id_token_hint=idtok123"));
    }

    #[test]
    fn parses_valid_callback_and_rejects_bad_state_or_client_id() {
        let ok = parse_callback_url(
            "http://127.0.0.1:1455/auth/callback?code=abc&state=st1&client_id=oaiapp_123",
            "st1",
            None,
        )
        .unwrap();
        assert_eq!(ok.code, "abc");
        assert_eq!(ok.client_id, "oaiapp_123");

        // Reauth omitting client_id reuses previous_client_id
        let reauth = parse_callback_url(
            "http://127.0.0.1:1455/auth/callback?code=xyz&state=st2",
            "st2",
            Some("oaiapp_prev"),
        )
        .unwrap();
        assert_eq!(reauth.client_id, "oaiapp_prev");

        // Reject dynamic_agent_client, wrong state, fragment, error
        assert!(
            parse_callback_url(
                "http://127.0.0.1:1455/auth/callback?code=abc&state=st1&client_id=dynamic_agent_client",
                "st1",
                None
            )
            .is_err()
        );
        assert!(
            parse_callback_url(
                "http://127.0.0.1:1455/auth/callback?code=abc&state=wrong&client_id=oaiapp_1",
                "st1",
                None
            )
            .is_err()
        );
        assert!(
            parse_callback_url(
                "http://127.0.0.1:1455/auth/callback?code=abc&state=st1&client_id=oaiapp_1#frag",
                "st1",
                None
            )
            .is_err()
        );
        assert!(
            parse_callback_url(
                "http://127.0.0.1:1455/auth/callback?error=access_denied&state=st1",
                "st1",
                None
            )
            .is_err()
        );
    }

    #[test]
    fn detects_structured_siwc_eligibility_rejection_without_echo_false_positives() {
        assert!(is_siwc_eligibility_rejection(
            Some(403),
            br#"{"error":{"code":"subscription_sharing_user_not_eligible","message":"blocked"}}"#
        ));
        assert!(is_siwc_eligibility_rejection(
            Some(502),
            br#"{"error":{"upstream_error":{"code":"subscription_sharing_user_not_eligible"}}}"#
        ));
        assert!(is_siwc_eligibility_rejection(
            Some(403),
            br#"{"error":{"message":"User is not eligible for subscription sharing."}}"#
        ));
        // Echoed string inside 400 message must NOT trigger false-positive account disable
        assert!(!is_siwc_eligibility_rejection(
            Some(400),
            br#"{"error":{"code":"invalid_request","message":"subscription_sharing_user_not_eligible"}}"#
        ));
    }
}
