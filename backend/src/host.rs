//! CPR 宿主调用封装：状态存储、OpenAI OAuth 账号列表、插件实例热重载同步

use gateway_plugin_sdk::{
    ErrorCode, PluginFault,
    call::{
        host::{
            self, AuthRuntimeAccount, StateDeleteRequest, StateDeleteResult, StateGetRequest,
            StateGetResult, StatePutRequest, StatePutResult,
        },
        middleware::{MiddlewareHeader, http::Version},
    },
    client::{HostClient, HttpBody, HttpFrame, HttpRequest as DispatchRequest},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

pub const STATE_LIMIT: usize = 60_000;

pub fn fault(message: impl Into<String>) -> PluginFault {
    PluginFault::new(ErrorCode::Rejected, message)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn now_secs() -> i64 {
    (now_ms() / 1000) as i64
}

pub async fn meta<I: Serialize, O: DeserializeOwned>(
    host: &HostClient,
    method: &str,
    input: I,
) -> Result<O, PluginFault> {
    let reply = host
        .call(
            method,
            serde_json::to_value(input).map_err(|_| fault("宿主请求编码失败"))?,
            vec![],
        )
        .await
        .map_err(|e| e.into_plugin_fault())?;
    if !reply.payload.is_empty() {
        return Err(fault("宿主元数据返回格式无效"));
    }
    serde_json::from_value(reply.result).map_err(|_| fault("宿主返回解码失败"))
}

pub async fn auth_runtime(
    host: &HostClient,
    account_id: &str,
) -> Result<AuthRuntimeAccount, PluginFault> {
    let r = host
        .call(
            host::AUTH_GET_RUNTIME,
            json!({}),
            serde_json::to_vec(&json!({ "account_id": account_id })).unwrap(),
        )
        .await
        .map_err(|e| e.into_plugin_fault())?;
    serde_json::from_slice(&r.payload).map_err(|_| fault("读取账户运行状态失败"))
}

pub async fn state_get(
    host: &HostClient,
    ns: &str,
    key: &str,
) -> Result<Option<host::StateRecord>, PluginFault> {
    let r: StateGetResult = meta(
        host,
        host::STATE_GET,
        StateGetRequest {
            namespace: ns.into(),
            key: key.into(),
        },
    )
    .await?;
    Ok(r.record)
}

pub async fn state_put<T: Serialize>(
    host: &HostClient,
    ns: &str,
    key: &str,
    value: &T,
    expected_version: Option<u64>,
) -> Result<u64, PluginFault> {
    let encoded = serde_json::to_value(value).map_err(|_| fault("状态编码失败"))?;
    if serde_json::to_vec(&encoded).unwrap().len() > STATE_LIMIT {
        return Err(fault("单条状态超过插件命名空间上限"));
    }
    let r: StatePutResult = meta(
        host,
        host::STATE_PUT,
        StatePutRequest {
            namespace: ns.into(),
            key: key.into(),
            value: encoded,
            expected_version,
        },
    )
    .await?;
    Ok(r.version)
}

pub async fn state_delete(host: &HostClient, ns: &str, key: &str) -> Result<(), PluginFault> {
    if let Some(r) = state_get(host, ns, key).await? {
        let _: StateDeleteResult = meta(
            host,
            host::STATE_DELETE,
            StateDeleteRequest {
                namespace: ns.into(),
                key: key.into(),
                expected_version: r.version,
            },
        )
        .await?;
    }
    Ok(())
}

pub async fn admin(
    host: &HostClient,
    method: &str,
    uri: &str,
    data: Option<Value>,
) -> Result<Value, PluginFault> {
    let body = data
        .map(|v| HttpBody::from_bytes(serde_json::to_vec(&v).unwrap()))
        .unwrap_or_else(HttpBody::empty);
    let mut r = host
        .dispatch_http(DispatchRequest {
            settings: Value::Null,
            method: method.into(),
            uri: uri.into(),
            version: Version::Http11,
            headers: vec![MiddlewareHeader {
                name: "content-type".into(),
                value: b"application/json".to_vec(),
            }],
            timeout_ms: Some(15_000),
            body,
        })
        .await?;
    let mut bytes = Vec::new();
    while let Some(frame) = r.body.read().await? {
        if let HttpFrame::Data(chunk) = frame {
            if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
                let _ = r.body.close().await;
                return Err(fault("宿主管理接口响应过大"));
            }
            bytes.extend_from_slice(&chunk);
        }
    }
    let parsed = serde_json::from_slice::<Value>(&bytes).ok();
    let msg = parsed
        .as_ref()
        .and_then(|v| v["message"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if !(200..300).contains(&r.status) {
        return Err(fault(match msg.as_deref() {
            Some(m) => format!("宿主接口失败（HTTP {}）：{m}", r.status),
            None => format!("宿主接口失败（HTTP {}）", r.status),
        }));
    }
    let v = parsed.ok_or_else(|| fault("宿主管理接口返回格式无效"))?;
    if v["code"] != 200 {
        return Err(fault(format!(
            "宿主接口返回异常：{}",
            msg.as_deref().unwrap_or("未知错误")
        )));
    }
    Ok(v["data"].clone())
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CprOpenAiAccount {
    pub id: String,
    pub name: String,
    pub email: Option<String>,
    pub plan_type: Option<String>,
    pub status: String,
    pub enabled: bool,
    pub authentication_kind: String,
    pub outbound_proxy_id: Option<String>,
    pub outbound_proxy_name: Option<String>,
    pub proxy_country: Option<String>,
    pub groups: Vec<String>,
    pub weight: Option<u64>,
    pub quota_5h_used: Option<f64>,
    pub quota_5h_reset_at: Option<String>,
    pub quota_5h_limit_percent: Option<u8>,
    pub quota_7d_used: Option<f64>,
    pub quota_7d_reset_at: Option<String>,
    pub quota_7d_limit_percent: Option<u8>,
    pub quota_limit_reached: bool,
}

#[derive(Default)]
struct ExtractedQuotaWindows {
    used_5h: Option<f64>,
    reset_5h: Option<String>,
    key_5h: Option<String>,
    used_7d: Option<f64>,
    reset_7d: Option<String>,
    key_7d: Option<String>,
}

fn classify_quota_key_slot(raw_key: &str) -> Option<&'static str> {
    let k = raw_key.trim().to_ascii_lowercase();
    if k.contains("7d") || k.contains("week") || k.contains("secondary") {
        Some("7d")
    } else if k.contains("5h") || k.contains("primary") {
        Some("5h")
    } else {
        None
    }
}

fn extract_quota_windows(windows: &Value) -> ExtractedQuotaWindows {
    let Some(list) = windows.as_array() else {
        return ExtractedQuotaWindows::default();
    };
    let mut out = ExtractedQuotaWindows::default();
    for prefer_account_wide in [true, false] {
        for w in list {
            let is_account_wide = w["accountWide"].as_bool().unwrap_or(true);
            if is_account_wide != prefer_account_wide {
                continue;
            }
            let used = w["usedPercent"]
                .as_f64()
                .or_else(|| w["limitReached"].as_bool().filter(|&b| b).map(|_| 100.0));
            let reset = w["resetAt"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let secs = w["windowSeconds"].as_u64().unwrap_or(0);
            let raw_key = w["key"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let key = raw_key.as_deref().unwrap_or_default().to_ascii_lowercase();
            let role = w["role"].as_str().unwrap_or_default().to_ascii_lowercase();
            let label = w["windowLabelDisplay"]
                .as_str()
                .or_else(|| w["labelDisplay"].as_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let slot = if (518_400..=691_200).contains(&secs) {
                Some("7d")
            } else if (14_400..=21_600).contains(&secs) {
                Some("5h")
            } else if (172_800..2_160_000).contains(&secs) {
                Some("7d")
            } else if secs > 0 {
                Some("5h")
            } else if key.contains("7d")
                || key.contains("week")
                || label.contains("周")
                || label.contains("7d")
                || role == "secondary"
            {
                Some("7d")
            } else if key.contains("5h")
                || label.contains("5小时")
                || label.contains("5h")
                || role == "primary"
            {
                Some("5h")
            } else {
                None
            };
            match slot {
                Some("5h") => {
                    if out.used_5h.is_none() {
                        out.used_5h = used;
                    }
                    if out.reset_5h.is_none() {
                        out.reset_5h = reset;
                    }
                    if out.key_5h.is_none() {
                        out.key_5h = raw_key;
                    }
                }
                Some("7d") => {
                    if out.used_7d.is_none() {
                        out.used_7d = used;
                    }
                    if out.reset_7d.is_none() {
                        out.reset_7d = reset;
                    }
                    if out.key_7d.is_none() {
                        out.key_7d = raw_key;
                    }
                }
                _ => {}
            }
        }
    }
    out
}

fn extract_quota_limits(
    quota_settings: &Value,
    key_5h: Option<&str>,
    key_7d: Option<&str>,
) -> (Option<u8>, Option<u8>) {
    let Some(obj) = quota_settings.as_object() else {
        return (None, None);
    };
    let read_pct = |k: &str| {
        obj.get(k)
            .and_then(|v| v["limitPercent"].as_u64())
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| (1..=100).contains(n))
    };
    let mut lim_5h = key_5h.and_then(read_pct);
    let mut lim_7d = key_7d.and_then(read_pct);
    for (k, v) in obj {
        let pct = v["limitPercent"]
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| (1..=100).contains(n));
        match classify_quota_key_slot(k) {
            Some("5h") if lim_5h.is_none() => lim_5h = pct,
            Some("7d") if lim_7d.is_none() => lim_7d = pct,
            _ => {}
        }
    }
    (lim_5h, lim_7d)
}

/// 分页读取 CPR 中所有 OpenAI OAuth 账号（用于双授权挂载列表）
pub async fn list_openai_oauth_accounts(
    host: &HostClient,
) -> Result<Vec<CprOpenAiAccount>, PluginFault> {
    let mut out = Vec::new();
    for page in 1..=200 {
        let data = admin(
            host,
            "GET",
            &format!("/api/admin/accounts?page={page}&pageSize=100"),
            None,
        )
        .await?;
        let items = data["items"]
            .as_array()
            .ok_or_else(|| fault("读取账号列表格式无效"))?;
        for item in items {
            let provider = item["provider"].as_str().unwrap_or_default();
            let auth_kind = item["authenticationKind"]
                .as_str()
                .or_else(|| item["authKind"].as_str())
                .unwrap_or("oauth");
            if !provider.eq_ignore_ascii_case("openai") || !auth_kind.eq_ignore_ascii_case("oauth")
            {
                continue;
            }
            let id = item["id"].as_str().unwrap_or_default().to_owned();
            if id.is_empty() {
                continue;
            }
            let groups = item["groups"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|g| g["name"].as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let outbound_proxy_name = item["outboundProxySummary"]["name"]
                .as_str()
                .or_else(|| item["outboundProxyEndpoint"].as_str())
                .or_else(|| item["outboundProxyName"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let proxy_country = item["outboundProxySummary"]["detectedLocation"]["countryCode"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let qw = extract_quota_windows(&item["quota"]["windows"]);
            let (quota_5h_limit_percent, quota_7d_limit_percent) = extract_quota_limits(
                &item["quotaSettings"],
                qw.key_5h.as_deref(),
                qw.key_7d.as_deref(),
            );
            let quota_limit_reached = item["quota"]["limitReached"].as_bool().unwrap_or(false);
            let weight = item["weight"].as_u64();
            out.push(CprOpenAiAccount {
                id,
                name: item["name"].as_str().unwrap_or_default().to_owned(),
                email: item["email"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                plan_type: item["planType"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                status: item["status"].as_str().unwrap_or("normal").to_owned(),
                enabled: item["enabled"].as_bool().unwrap_or(false),
                authentication_kind: auth_kind.to_owned(),
                outbound_proxy_id: item["outboundProxyId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                outbound_proxy_name,
                proxy_country,
                groups,
                weight,
                quota_5h_used: qw.used_5h,
                quota_5h_reset_at: qw.reset_5h,
                quota_5h_limit_percent,
                quota_7d_used: qw.used_7d,
                quota_7d_reset_at: qw.reset_7d,
                quota_7d_limit_percent,
                quota_limit_reached,
            });
        }
        let page_meta = &data["page"];
        let total_pages = page_meta["totalPages"].as_u64();
        let total = page_meta["total"]
            .as_u64()
            .or_else(|| data["summary"]["total"].as_u64())
            .or_else(|| data["total"].as_u64())
            .unwrap_or(0) as usize;
        if items.is_empty() {
            break;
        }
        if let Some(tp) = total_pages {
            if page as u64 >= tp {
                break;
            }
        } else if items.len() < 100 || (total > 0 && page * 100 >= total) {
            break;
        }
    }
    Ok(out)
}

pub const UPSTREAM_CONTRIBUTION_ID: &str = "personal.cpr-siwc.upstream-adapter";

/// 检查当前插件实例是否已绑定 `upstream_adapter` 能力（缺绑定时 CPR 会忽略所有已注册适配器）
pub async fn has_upstream_binding(host: &HostClient, instance_id: &str) -> bool {
    let Ok(list) = admin(host, "GET", "/api/admin/plugins/instances", None).await else {
        return true;
    };
    let Some(instances) = list.as_array() else {
        return true;
    };
    let Some(current) = instances
        .iter()
        .find(|item| item["id"].as_str() == Some(instance_id))
    else {
        return true;
    };
    current["bindings"].as_array().is_some_and(|arr| {
        arr.iter().any(|b| {
            b["contribution"].as_str() == Some(UPSTREAM_CONTRIBUTION_ID)
                && b["stage"].as_str() == Some("upstream")
        })
    })
}

/// 将最新启用的 SIWC 账号列表写入 `configuration.enabledAccountIds` 并递增 `syncNonce`
/// （同时自动补全缺失的 `upstream` 能力绑定），触发 CPR 宿主以新配置启动候选进程并执行 `upstream_adapter.register`；
/// `secrets` 传空对象以保留已保存的 `encryptionKey`。
pub async fn trigger_adapter_resync(
    host: &HostClient,
    instance_id: &str,
    enabled_account_ids: &[String],
) -> Result<u64, PluginFault> {
    let list = admin(host, "GET", "/api/admin/plugins/instances", None).await?;
    let instances = list
        .as_array()
        .ok_or_else(|| fault("读取插件实例列表失败"))?;
    let current = instances
        .iter()
        .find(|item| item["id"].as_str() == Some(instance_id))
        .ok_or_else(|| fault("未找到当前插件实例，无法自动同步适配器绑定"))?;

    let mut cfg = current["configuration"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let next_nonce = cfg
        .get("syncNonce")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .saturating_add(1);
    let mut normalized_ids: Vec<String> = enabled_account_ids
        .iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    normalized_ids.sort();
    normalized_ids.dedup();
    cfg.insert("syncNonce".into(), json!(next_nonce));
    cfg.insert("enabledAccountIds".into(), json!(normalized_ids));

    let mut bindings = current["bindings"].as_array().cloned().unwrap_or_default();
    let has_binding = bindings.iter().any(|b| {
        b["contribution"].as_str() == Some(UPSTREAM_CONTRIBUTION_ID)
            && b["stage"].as_str() == Some("upstream")
    });
    if !has_binding {
        bindings.push(json!({
            "contribution": UPSTREAM_CONTRIBUTION_ID,
            "stage": "upstream",
            "order": 0,
            "failurePolicy": "reject",
            "clientKeyIds": [],
            "accountGroupIds": [],
            "providerIds": ["openai"],
            "models": [],
            "identityBindings": []
        }));
    }

    let payload = json!({
        "id": instance_id,
        "instance": {
            "expectedRevision": current["revision"],
            "name": current["name"],
            "artifactSha256": current["artifactSha256"],
            "enabled": current["enabled"],
            "configuration": Value::Object(cfg),
            "secrets": {},
            "bindings": Value::Array(bindings),
        }
    });
    let res = admin(
        host,
        "POST",
        "/api/admin/plugins/instances/update",
        Some(payload),
    )
    .await?;
    Ok(res["configRevision"].as_u64().unwrap_or(next_nonce))
}
