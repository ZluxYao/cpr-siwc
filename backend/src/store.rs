//! SIWC 双授权持久化状态存储（每账号独立加密槽位 + 索引 + OAuth 临时会话 + 刷新单飞锁）

use crate::{
    crypto::SecretBox,
    host::{fault, now_ms, state_delete, state_get, state_put},
};
use gateway_plugin_sdk::{PluginFault, client::HostClient};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};
use tokio::sync::Mutex;

const NS_SIWC: &str = "siwc";
const NS_SESSIONS: &str = "auth_sessions";
const NS_CONFIG: &str = "config";
const KEY_INDEX: &str = "index";
const KEY_SETTINGS: &str = "settings";

pub const AUTH_SESSION_TTL_MS: u64 = 15 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Eligibility {
    #[default]
    Unverified,
    Verified,
    Ineligible,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginSettings {
    pub default_agent_name: String,
    pub verify_model: String,
    pub refresh_lead_seconds: u64,
    pub auto_sync_adapter: bool,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            default_agent_name: "CPR-SIWC".into(),
            verify_model: "gpt-5.4-mini".into(),
            refresh_lead_seconds: 600,
            auto_sync_adapter: true,
        }
    }
}

impl PluginSettings {
    pub fn validate(&self) -> Result<(), String> {
        let name = self.default_agent_name.trim();
        if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
            return Err("默认应用名须为 1–64 个可见字符".into());
        }
        let model = self.verify_model.trim();
        if model.is_empty() || model.len() > 128 || model.chars().any(char::is_whitespace) {
            return Err("验证模型名无效".into());
        }
        if !(60..=3600).contains(&self.refresh_lead_seconds) {
            return Err("提前刷新余量须在 60 至 3600 秒之间".into());
        }
        Ok(())
    }
}

/// 解密后的 SIWC 敏感令牌，故意不实现 `Debug` 防意外日志泄露
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiwcTokens {
    pub access_token: String,
    pub refresh_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
}

/// 持久化在 `siwc` 命名空间的单账号元数据 + 加密令牌槽位
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSiwcSlot {
    pub account_id: String,
    pub enabled: bool,
    pub eligibility: Eligibility,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eligibility_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at_ms: Option<u64>,
    pub agent_name: String,
    pub host_id: String,
    pub client_id: String,
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    pub scopes: Vec<String>,
    pub expires_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest_refresh_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_refresh_after_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_refresh_at_ms: Option<u64>,
    #[serde(default)]
    pub consecutive_refresh_failures: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_refresh_error: Option<String>,
    pub updated_at_ms: u64,
    /// AES-256-GCM 密文（AAD = account_id）
    pub tokens_enc: String,
}

impl StoredSiwcSlot {
    pub fn public_view(&self) -> SiwcSlotPublicView {
        SiwcSlotPublicView {
            account_id: self.account_id.clone(),
            bound: true,
            enabled: self.enabled,
            eligibility: self.eligibility,
            eligibility_error: self.eligibility_error.clone(),
            checked_at_ms: self.checked_at_ms,
            agent_name: self.agent_name.clone(),
            client_id_prefix: self.client_id.chars().take(16).collect(),
            subject_prefix: self.subject.chars().take(16).collect(),
            email: self.email.clone(),
            expires_at_ms: self.expires_at_ms,
            earliest_refresh_at_ms: self.earliest_refresh_at_ms,
            last_refresh_at_ms: self.last_refresh_at_ms,
            consecutive_refresh_failures: self.consecutive_refresh_failures,
            last_refresh_error: self.last_refresh_error.clone(),
            updated_at_ms: self.updated_at_ms,
        }
    }

    pub fn decrypt_tokens(&self, box_: &SecretBox) -> Result<SiwcTokens, PluginFault> {
        let plain = box_
            .decrypt(&self.account_id, &self.tokens_enc)
            .map_err(fault)?;
        serde_json::from_slice(&plain).map_err(|_| fault("SIWC 令牌数据损坏，请重新授权"))
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SiwcSlotPublicView {
    pub account_id: String,
    pub bound: bool,
    pub enabled: bool,
    pub eligibility: Eligibility,
    pub eligibility_error: Option<String>,
    pub checked_at_ms: Option<u64>,
    pub agent_name: String,
    pub client_id_prefix: String,
    pub subject_prefix: String,
    pub email: Option<String>,
    pub expires_at_ms: u64,
    pub earliest_refresh_at_ms: Option<u64>,
    pub last_refresh_at_ms: Option<u64>,
    pub consecutive_refresh_failures: u32,
    pub last_refresh_error: Option<String>,
    pub updated_at_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AccountIndex {
    account_ids: Vec<String>,
}

/// 临时 OAuth 授权会话（敏感 PKCE verifier 同样加密存库）
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredAuthSession {
    pub session_id: String,
    pub account_id: String,
    pub agent_name: String,
    pub host_id: String,
    pub previous_client_id: Option<String>,
    pub state: String,
    pub nonce: String,
    pub verifier_enc: String,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

/// 按账号粒度的刷新单飞互斥锁，防止并发请求同时消耗一次性 `refresh_token`
#[derive(Default)]
pub struct RefreshLocks {
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl RefreshLocks {
    pub async fn for_account(&self, account_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().await;
        map.entry(account_id.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
}

fn slot_key(account_id: &str) -> String {
    format!("acct:{account_id}")
}

fn session_key(session_id: &str) -> String {
    format!("sess:{session_id}")
}

pub async fn load_settings(
    host: &HostClient,
    fallback_agent_name: &str,
) -> Result<PluginSettings, PluginFault> {
    if let Some(rec) = state_get(host, NS_CONFIG, KEY_SETTINGS).await?
        && let Ok(mut s) = serde_json::from_value::<PluginSettings>(rec.value)
    {
        if s.default_agent_name.trim().is_empty() {
            s.default_agent_name = fallback_agent_name.to_owned();
        }
        return Ok(s);
    }
    Ok(PluginSettings {
        default_agent_name: if fallback_agent_name.trim().is_empty() {
            "CPR-SIWC".into()
        } else {
            fallback_agent_name.trim().to_owned()
        },
        ..PluginSettings::default()
    })
}

pub async fn save_settings(
    host: &HostClient,
    settings: &PluginSettings,
) -> Result<(), PluginFault> {
    settings.validate().map_err(fault)?;
    let existing = state_get(host, NS_CONFIG, KEY_SETTINGS).await?;
    let ver = existing.map(|r| r.version);
    state_put(host, NS_CONFIG, KEY_SETTINGS, settings, ver).await?;
    Ok(())
}

pub async fn list_bound_account_ids(host: &HostClient) -> Result<Vec<String>, PluginFault> {
    let Some(rec) = state_get(host, NS_SIWC, KEY_INDEX).await? else {
        return Ok(Vec::new());
    };
    let idx: AccountIndex = serde_json::from_value(rec.value).unwrap_or_default();
    Ok(idx.account_ids)
}

async fn ensure_in_index(host: &HostClient, account_id: &str) -> Result<(), PluginFault> {
    for _ in 0..4 {
        let existing = state_get(host, NS_SIWC, KEY_INDEX).await?;
        let ver = existing.as_ref().map(|r| r.version);
        let mut idx: AccountIndex = existing
            .and_then(|r| serde_json::from_value(r.value).ok())
            .unwrap_or_default();
        if idx.account_ids.iter().any(|id| id == account_id) {
            return Ok(());
        }
        idx.account_ids.push(account_id.to_owned());
        idx.account_ids.sort();
        idx.account_ids.dedup();
        if state_put(host, NS_SIWC, KEY_INDEX, &idx, ver).await.is_ok() {
            return Ok(());
        }
    }
    Err(fault("更新 SIWC 账号索引冲突，请重试"))
}

async fn remove_from_index(host: &HostClient, account_id: &str) -> Result<(), PluginFault> {
    for _ in 0..4 {
        let Some(existing) = state_get(host, NS_SIWC, KEY_INDEX).await? else {
            return Ok(());
        };
        let ver = Some(existing.version);
        let mut idx: AccountIndex = serde_json::from_value(existing.value).unwrap_or_default();
        let before = idx.account_ids.len();
        idx.account_ids.retain(|id| id != account_id);
        if idx.account_ids.len() == before {
            return Ok(());
        }
        if state_put(host, NS_SIWC, KEY_INDEX, &idx, ver).await.is_ok() {
            return Ok(());
        }
    }
    Err(fault("移除 SIWC 账号索引冲突，请重试"))
}

pub async fn get_slot(
    host: &HostClient,
    account_id: &str,
) -> Result<Option<(StoredSiwcSlot, u64)>, PluginFault> {
    let Some(rec) = state_get(host, NS_SIWC, &slot_key(account_id)).await? else {
        return Ok(None);
    };
    let slot: StoredSiwcSlot =
        serde_json::from_value(rec.value).map_err(|_| fault("SIWC 账号状态格式无效"))?;
    Ok(Some((slot, rec.version)))
}

pub async fn put_slot(
    host: &HostClient,
    slot: &StoredSiwcSlot,
    expected_version: Option<u64>,
) -> Result<u64, PluginFault> {
    let ver = state_put(
        host,
        NS_SIWC,
        &slot_key(&slot.account_id),
        slot,
        expected_version,
    )
    .await?;
    ensure_in_index(host, &slot.account_id).await?;
    Ok(ver)
}

pub async fn delete_slot(host: &HostClient, account_id: &str) -> Result<(), PluginFault> {
    state_delete(host, NS_SIWC, &slot_key(account_id)).await?;
    remove_from_index(host, account_id).await?;
    Ok(())
}

pub async fn list_all_slots(host: &HostClient) -> Result<Vec<StoredSiwcSlot>, PluginFault> {
    let ids = list_bound_account_ids(host).await?;
    let mut slots = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some((slot, _)) = get_slot(host, &id).await? {
            slots.push(slot);
        }
    }
    Ok(slots)
}

pub async fn list_enabled_account_ids(host: &HostClient) -> Result<Vec<String>, PluginFault> {
    let slots = list_all_slots(host).await?;
    Ok(slots
        .into_iter()
        .filter(|s| s.enabled && s.eligibility != Eligibility::Ineligible)
        .map(|s| s.account_id)
        .collect())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AuthSessionIndex {
    entries: Vec<AuthSessionIndexEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthSessionIndexEntry {
    session_id: String,
    account_id: String,
    expires_at_ms: u64,
}

const KEY_SESSION_INDEX: &str = "index";

pub async fn prune_expired_auth_sessions(host: &HostClient) -> Result<(), PluginFault> {
    let now = now_ms();
    let Some(existing) = state_get(host, NS_SESSIONS, KEY_SESSION_INDEX).await? else {
        return Ok(());
    };
    let ver = Some(existing.version);
    let mut idx: AuthSessionIndex = serde_json::from_value(existing.value).unwrap_or_default();
    let mut expired_ids = Vec::new();
    idx.entries.retain(|e| {
        if e.expires_at_ms <= now {
            expired_ids.push(e.session_id.clone());
            false
        } else {
            true
        }
    });
    if expired_ids.is_empty() {
        return Ok(());
    }
    for sid in expired_ids {
        let _ = state_delete(host, NS_SESSIONS, &session_key(&sid)).await;
    }
    let _ = state_put(host, NS_SESSIONS, KEY_SESSION_INDEX, &idx, ver).await;
    Ok(())
}

pub async fn put_auth_session(
    host: &HostClient,
    session: &StoredAuthSession,
) -> Result<(), PluginFault> {
    let now = now_ms();
    // 先清理已过期会话与同账号多余未消费旧会话，避免撑爆 auth_sessions 256 条记录上限
    let existing = state_get(host, NS_SESSIONS, KEY_SESSION_INDEX).await?;
    let ver = existing.as_ref().map(|r| r.version);
    let mut idx: AuthSessionIndex = existing
        .and_then(|r| serde_json::from_value(r.value).ok())
        .unwrap_or_default();
    let mut to_delete = Vec::new();
    idx.entries.retain(|e| {
        if e.expires_at_ms <= now {
            to_delete.push(e.session_id.clone());
            false
        } else {
            true
        }
    });
    // 单账号最多保留最近 2 条旧会话（加上新插入共 3 条）
    let mut same_acct_count = 0usize;
    for i in (0..idx.entries.len()).rev() {
        if idx.entries[i].account_id == session.account_id {
            same_acct_count += 1;
            if same_acct_count > 2 {
                let removed = idx.entries.remove(i);
                to_delete.push(removed.session_id);
            }
        }
    }
    for sid in to_delete {
        let _ = state_delete(host, NS_SESSIONS, &session_key(&sid)).await;
    }

    state_put(
        host,
        NS_SESSIONS,
        &session_key(&session.session_id),
        session,
        None,
    )
    .await?;

    idx.entries.push(AuthSessionIndexEntry {
        session_id: session.session_id.clone(),
        account_id: session.account_id.clone(),
        expires_at_ms: session.expires_at_ms,
    });
    let _ = state_put(host, NS_SESSIONS, KEY_SESSION_INDEX, &idx, ver).await;
    Ok(())
}

pub async fn take_auth_session(
    host: &HostClient,
    session_id: &str,
) -> Result<StoredAuthSession, PluginFault> {
    let key = session_key(session_id);
    let Some(rec) = state_get(host, NS_SESSIONS, &key).await? else {
        return Err(fault("授权会话不存在或已过期，请重新生成授权链接"));
    };
    // 消费即删，防止重放，并从索引移除
    let _ = state_delete(host, NS_SESSIONS, &key).await;
    if let Ok(Some(existing)) = state_get(host, NS_SESSIONS, KEY_SESSION_INDEX).await {
        let ver = Some(existing.version);
        let mut idx: AuthSessionIndex = serde_json::from_value(existing.value).unwrap_or_default();
        idx.entries.retain(|e| e.session_id != session_id);
        let _ = state_put(host, NS_SESSIONS, KEY_SESSION_INDEX, &idx, ver).await;
    }
    let session: StoredAuthSession =
        serde_json::from_value(rec.value).map_err(|_| fault("授权会话数据无效"))?;
    if session.expires_at_ms <= now_ms() {
        return Err(fault("授权会话已超过 15 分钟有效期，请重新生成授权链接"));
    }
    Ok(session)
}
