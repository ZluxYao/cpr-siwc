//! CPR SIWC 双授权插件主入口：注册 upstream_adapter v5、management v2 与 maintenance

mod crypto;
mod gateway;
mod host;
mod siwc;
mod store;

use crate::{
    crypto::SecretBox,
    host::{
        auth_runtime, fault, has_upstream_binding, list_openai_oauth_accounts, now_ms,
        trigger_adapter_resync,
    },
    siwc::{
        JwksCache, SIWC_RESPONSES_URL, begin_authorization, complete_authorization,
        ensure_fresh_access_token, verify_eligibility,
    },
    store::{
        Eligibility, PluginSettings, RefreshLocks, delete_slot, get_slot, list_all_slots,
        list_enabled_account_ids, load_settings, prune_expired_auth_sessions, put_slot,
        save_settings,
    },
};
use gateway_plugin_sdk::{
    CallBudgets, Manifest, PluginFault, Stage,
    call::{
        management::{
            ManagementPage, ManagementRegistration, ManagementRequest, ManagementResource,
            ManagementResponse, ManagementRoute,
        },
        upstream_adapter::{
            BuiltinProvider, UpstreamAdapterDeclaration, UpstreamAdapterRegistration, UpstreamPath,
            UpstreamPathPurpose, UpstreamTransport,
        },
    },
    client::{
        Empty, HostClient, PluginBuilder, PluginSession, ResponseStream, SessionConfig, TypedCall,
        TypedReply, methods,
    },
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, num::NonZeroUsize, sync::Arc};

struct Runtime {
    instance_id: String,
    default_agent_from_cfg: String,
    secret_box: SecretBox,
    jwks_cache: Arc<JwksCache>,
    refresh_locks: Arc<RefreshLocks>,
    /// 启动握手时从 `configuration.enabledAccountIds` 读取的已排序接管账号快照。
    /// CPR 在 `Stage::Registration` 阶段尚未激活私有状态 fence，注册适配器必须直接读此快照而不能调用 `host.state.*`。
    configured_enabled_ids: Vec<String>,
}

fn management_registration() -> ManagementRegistration {
    let routes = [
        ("GET", "api/bootstrap"),
        ("POST", "api/settings"),
        ("POST", "api/siwc/begin"),
        ("POST", "api/siwc/complete"),
        ("POST", "api/siwc/verify"),
        ("POST", "api/siwc/toggle"),
        ("POST", "api/siwc/refresh"),
        ("POST", "api/siwc/unbind"),
        ("POST", "api/adapter/sync"),
    ]
    .into_iter()
    .map(|(method, path)| ManagementRoute {
        method: method.into(),
        path: path.into(),
        request_content_types: if method == "GET" {
            vec![]
        } else {
            vec!["application/json".into()]
        },
        response_content_types: vec!["application/json".into()],
    })
    .collect();

    ManagementRegistration {
        routes,
        resources: ["web/index.html", "web/app.js", "web/app.css"]
            .into_iter()
            .map(|p| ManagementResource {
                path: p.into(),
                public: false,
            })
            .collect(),
        pages: vec![ManagementPage {
            id: "cpr-siwc".into(),
            title: "SIWC 双授权".into(),
            description: Some(concat!("v", env!("CARGO_PKG_VERSION")).into()),
            entry: "web/index.html".into(),
            icon: None,
        }],
        callbacks: vec![],
    }
}

fn json_reply(status: u16, value: Value) -> TypedReply<ManagementResponse> {
    TypedReply::new(ManagementResponse {
        status,
        content_type: "application/json".into(),
        headers: vec![],
    })
    .with_payload(serde_json::to_vec(&value).unwrap())
}

fn parse_body(payload: &[u8]) -> Result<Value, PluginFault> {
    if payload.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(payload).map_err(|_| fault("请求体不是有效 JSON"))
}

async fn handle_management(
    rt: Arc<Runtime>,
    call: TypedCall<ManagementRequest>,
) -> Result<TypedReply<ManagementResponse>, PluginFault> {
    let h = &call.host;
    let route = (call.request.method.as_str(), call.request.path.as_str());

    let result: Result<Value, PluginFault> = async {
        match route {
            ("GET", "api/bootstrap") => {
                let settings = load_settings(h, &rt.default_agent_from_cfg).await?;
                let cpr_accounts = list_openai_oauth_accounts(h).await?;
                let slots = list_all_slots(h).await?;
                let mut slot_map: BTreeMap<String, store::StoredSiwcSlot> = slots
                    .into_iter()
                    .map(|s| (s.account_id.clone(), s))
                    .collect();

                let mut rows = Vec::with_capacity(cpr_accounts.len());
                let mut bound_count = 0usize;
                let mut enabled_count = 0usize;
                let mut verified_count = 0usize;
                let mut ineligible_count = 0usize;

                for acct in cpr_accounts {
                    let slot_view = slot_map.remove(&acct.id).map(|s| {
                        bound_count += 1;
                        if s.enabled && s.eligibility != Eligibility::Ineligible {
                            enabled_count += 1;
                        }
                        match s.eligibility {
                            Eligibility::Verified => verified_count += 1,
                            Eligibility::Ineligible => ineligible_count += 1,
                            Eligibility::Unverified => {}
                        }
                        s.public_view()
                    });
                    rows.push(json!({
                        "account": acct,
                        "siwc": slot_view,
                    }));
                }

                // 残留在插件里但 CPR 中已删除的孤儿 SIWC 槽位计数
                let orphan_ids: Vec<String> = slot_map.into_keys().collect();
                let upstream_bound = has_upstream_binding(h, &rt.instance_id).await;

                Ok(json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "instanceId": rt.instance_id,
                    "hasCustomEncryptionKey": rt.secret_box.has_custom_key,
                    "hasUpstreamBinding": upstream_bound,
                    "responsesEndpoint": SIWC_RESPONSES_URL,
                    "settings": settings,
                    "summary": {
                        "totalOAuth": rows.len(),
                        "bound": bound_count,
                        "enabled": enabled_count,
                        "verified": verified_count,
                        "ineligible": ineligible_count,
                        "orphans": orphan_ids.len(),
                    },
                    "orphanAccountIds": orphan_ids,
                    "items": rows,
                }))
            }
            ("POST", "api/settings") => {
                let body = parse_body(&call.payload)?;
                let next: PluginSettings =
                    serde_json::from_value(body).map_err(|_| fault("设置参数格式无效"))?;
                save_settings(h, &next).await?;
                Ok(json!({ "ok": true, "settings": next }))
            }
            ("POST", "api/siwc/begin") => {
                let body = parse_body(&call.payload)?;
                let account_id = body["accountId"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| fault("缺少 accountId"))?;
                let agent_name = body["agentName"].as_str();
                let force_new = body["forceNew"].as_bool().unwrap_or(false);
                let settings = load_settings(h, &rt.default_agent_from_cfg).await?;
                let res = begin_authorization(
                    h,
                    &rt.secret_box,
                    &settings,
                    account_id,
                    agent_name,
                    force_new,
                )
                .await?;
                Ok(serde_json::to_value(res).unwrap())
            }
            ("POST", "api/siwc/complete") => {
                let body = parse_body(&call.payload)?;
                let session_id = body["sessionId"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| fault("缺少 sessionId"))?;
                let callback_url = body["callbackUrl"]
                    .as_str()
                    .ok_or_else(|| fault("缺少 callbackUrl"))?;
                let auto_verify = body["autoVerify"].as_bool().unwrap_or(false);
                let auto_enable = body["autoEnable"].as_bool().unwrap_or(false);
                let settings = load_settings(h, &rt.default_agent_from_cfg).await?;
                let mut slot = complete_authorization(
                    h,
                    &rt.secret_box,
                    &rt.jwks_cache,
                    &settings,
                    session_id,
                    callback_url,
                )
                .await?;
                let mut verify_result = Value::Null;
                let mut verify_error: Option<String> = None;
                let mut adapter_synced = false;
                let mut sync_error: Option<String> = None;

                if auto_verify {
                    match verify_eligibility(
                        h,
                        &rt.secret_box,
                        &rt.jwks_cache,
                        &rt.refresh_locks,
                        &settings,
                        &slot.account_id,
                        None,
                    )
                    .await
                    {
                        Ok(vres) => {
                            let verified = vres.eligibility == Eligibility::Verified;
                            verify_result = serde_json::to_value(&vres).unwrap_or(Value::Null);
                            if let Ok(Some((latest, ver))) = get_slot(h, &slot.account_id).await {
                                slot = latest;
                                if verified && auto_enable {
                                    slot.enabled = true;
                                    slot.updated_at_ms = now_ms();
                                    if let Err(err) = put_slot(h, &slot, Some(ver)).await {
                                        sync_error = Some(err.message);
                                    } else if settings.auto_sync_adapter {
                                        let enabled_ids =
                                            list_enabled_account_ids(h).await.unwrap_or_default();
                                        match trigger_adapter_resync(
                                            h,
                                            &rt.instance_id,
                                            &enabled_ids,
                                        )
                                        .await
                                        {
                                            Ok(_) => adapter_synced = true,
                                            Err(err) => sync_error = Some(err.message),
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => verify_error = Some(err.message),
                    }
                }

                Ok(json!({
                    "ok": true,
                    "slot": slot.public_view(),
                    "verifyResult": verify_result,
                    "verifyError": verify_error,
                    "adapterSynced": adapter_synced,
                    "syncError": sync_error,
                }))
            }
            ("POST", "api/siwc/verify") => {
                let body = parse_body(&call.payload)?;
                let account_id = body["accountId"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| fault("缺少 accountId"))?;
                let model = body["model"].as_str();
                let settings = load_settings(h, &rt.default_agent_from_cfg).await?;
                let res = verify_eligibility(
                    h,
                    &rt.secret_box,
                    &rt.jwks_cache,
                    &rt.refresh_locks,
                    &settings,
                    account_id,
                    model,
                )
                .await?;
                let mut synced = false;
                if res.eligibility == Eligibility::Ineligible && settings.auto_sync_adapter {
                    let enabled_ids = list_enabled_account_ids(h).await.unwrap_or_default();
                    synced = trigger_adapter_resync(h, &rt.instance_id, &enabled_ids)
                        .await
                        .is_ok();
                }
                Ok(json!({
                    "ok": true,
                    "result": res,
                    "adapterSynced": synced,
                }))
            }
            ("POST", "api/siwc/toggle") => {
                let body = parse_body(&call.payload)?;
                let account_id = body["accountId"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| fault("缺少 accountId"))?;
                let enable = body["enabled"]
                    .as_bool()
                    .ok_or_else(|| fault("缺少 enabled 布尔值"))?;
                let force = body["force"].as_bool().unwrap_or(false);
                let Some((mut slot, ver)) = get_slot(h, account_id).await? else {
                    return Err(fault("该账号尚未绑定 SIWC，请先完成授权绑定"));
                };
                if enable {
                    if slot.eligibility == Eligibility::Ineligible && !force {
                        return Err(fault(
                            "该账号上次资格验证被 OpenAI 拒绝（403），请重新验证通过后再启用",
                        ));
                    }
                    if slot.eligibility == Eligibility::Unverified && !force {
                        return Err(fault(
                            "该账号尚未完成 SIWC 资格验证，请先点击「验证资格」确认非 403 后再开启",
                        ));
                    }
                }
                slot.enabled = enable;
                slot.updated_at_ms = now_ms();
                put_slot(h, &slot, Some(ver)).await?;

                let settings = load_settings(h, &rt.default_agent_from_cfg).await?;
                let mut sync_error = None;
                let mut adapter_synced = false;
                if settings.auto_sync_adapter {
                    let enabled_ids = list_enabled_account_ids(h).await?;
                    match trigger_adapter_resync(h, &rt.instance_id, &enabled_ids).await {
                        Ok(_) => adapter_synced = true,
                        Err(e) => sync_error = Some(e.message),
                    }
                }
                Ok(json!({
                    "ok": true,
                    "slot": slot.public_view(),
                    "adapterSynced": adapter_synced,
                    "syncError": sync_error,
                }))
            }
            ("POST", "api/siwc/refresh") => {
                let body = parse_body(&call.payload)?;
                let account_id = body["accountId"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| fault("缺少 accountId"))?;
                let runtime = auth_runtime(h, account_id).await?;
                if !runtime.enabled {
                    return Err(fault(
                        "该 OpenAI 账号在 CPR 中处于停用状态，请先在 CPR 启用该账号后再刷新 SIWC 令牌",
                    ));
                }
                let settings = load_settings(h, &rt.default_agent_from_cfg).await?;
                let (slot, _) = ensure_fresh_access_token(
                    h,
                    &rt.secret_box,
                    &rt.jwks_cache,
                    &rt.refresh_locks,
                    &settings,
                    account_id,
                    runtime.credential_revision,
                    true,
                )
                .await?;
                Ok(json!({
                    "ok": true,
                    "slot": slot.public_view(),
                }))
            }
            ("POST", "api/siwc/unbind") => {
                let body = parse_body(&call.payload)?;
                let account_id = body["accountId"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| fault("缺少 accountId"))?;
                let was_enabled = get_slot(h, account_id)
                    .await?
                    .is_some_and(|(s, _)| s.enabled);
                delete_slot(h, account_id).await?;
                let settings = load_settings(h, &rt.default_agent_from_cfg).await?;
                let mut adapter_synced = false;
                if was_enabled && settings.auto_sync_adapter {
                    let enabled_ids = list_enabled_account_ids(h).await.unwrap_or_default();
                    adapter_synced = trigger_adapter_resync(h, &rt.instance_id, &enabled_ids)
                        .await
                        .is_ok();
                }
                Ok(json!({
                    "ok": true,
                    "accountId": account_id,
                    "adapterSynced": adapter_synced,
                }))
            }
            ("POST", "api/adapter/sync") => {
                // 先读出已启用账号列表，再写入配置并触发实例重载，避免重载期间对旧进程做额外状态回调
                let enabled_ids = list_enabled_account_ids(h).await?;
                let rev = trigger_adapter_resync(h, &rt.instance_id, &enabled_ids).await?;
                Ok(json!({
                    "ok": true,
                    "configRevision": rev,
                    "enabledAccountIds": enabled_ids,
                }))
            }
            _ => Err(fault("未知的插件管理路由")),
        }
    }
    .await;

    match result {
        Ok(v) => Ok(json_reply(200, v)),
        Err(err) => Ok(json_reply(400, json!({ "error": err.message }))),
    }
}

fn parse_configured_enabled_ids(cfg: &Value) -> Vec<String> {
    let mut ids: Vec<String> = cfg
        .get("enabledAccountIds")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids.dedup();
    ids
}

fn build_adapter_registration(enabled_ids: &[String]) -> UpstreamAdapterRegistration {
    if enabled_ids.is_empty() {
        return UpstreamAdapterRegistration { adapters: vec![] };
    }
    UpstreamAdapterRegistration {
        adapters: vec![UpstreamAdapterDeclaration {
            id: "openai-siwc".into(),
            provider: BuiltinProvider::OpenAi,
            base_url: "https://api.openai.com/v1/".into(),
            paths: vec![UpstreamPath {
                path: "responses".into(),
                purpose: UpstreamPathPurpose::Inference,
            }],
            authentication_kinds: vec!["oauth".into()],
            transport: UpstreamTransport::HttpSse,
            protocol: "openai".into(),
            models: vec![],
            account_ids: enabled_ids.to_vec(),
        }],
    }
}

async fn handle_maintenance(rt: Arc<Runtime>, host: HostClient) -> Result<(), PluginFault> {
    let _ = prune_expired_auth_sessions(&host).await;
    let settings = load_settings(&host, &rt.default_agent_from_cfg).await?;
    let slots = list_all_slots(&host).await?;
    let lead_ms = settings.refresh_lead_seconds.saturating_mul(1000);
    let now = now_ms();
    for slot in slots {
        if slot.eligibility == Eligibility::Ineligible {
            continue;
        }
        if slot.expires_at_ms > now.saturating_add(lead_ms) {
            continue;
        }
        if slot.next_refresh_after_ms.is_some_and(|t| t > now) {
            continue;
        }
        if let Ok(runtime) = auth_runtime(&host, &slot.account_id).await
            && runtime.enabled
        {
            let _ = ensure_fresh_access_token(
                &host,
                &rt.secret_box,
                &rt.jwks_cache,
                &rt.refresh_locks,
                &settings,
                &slot.account_id,
                runtime.credential_revision,
                false,
            )
            .await;
        }
    }
    // 后台漂移检测：若运行中 403 标红或外部变更导致当前启用集合与握手配置快照不一致，安全触发适配器重同步
    if settings.auto_sync_adapter {
        let mut current = list_enabled_account_ids(&host).await?;
        current.sort();
        current.dedup();
        if current != rt.configured_enabled_ids {
            let _ = trigger_adapter_resync(&host, &rt.instance_id, &current).await;
        }
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut session = PluginSession::accept(
        tokio::io::stdin(),
        tokio::io::stdout(),
        SessionConfig::default(),
    )
    .await?;
    let manifest = Manifest::from_author_slice(include_bytes!("../../plugin.json"))?;
    let hs = session.handshake().clone();
    if hs.plugin_id != manifest.plugin_id()? || hs.contributes != manifest.contributes {
        return Err("插件握手身份不匹配".into());
    }
    session.set_call_budgets(CallBudgets::from([
        (Stage::Maintenance, 120_000),
        (Stage::Management, 120_000),
        (Stage::Upstream, 120_000),
    ]))?;

    let enc_key = hs
        .configuration
        .get("encryptionKey")
        .and_then(Value::as_str);
    let default_agent = hs
        .configuration
        .get("agentName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("CPR-SIWC")
        .to_owned();

    let configured_enabled_ids = parse_configured_enabled_ids(&hs.configuration);

    let runtime = Arc::new(Runtime {
        instance_id: hs.instance_id.clone(),
        default_agent_from_cfg: default_agent,
        secret_box: SecretBox::from_config(enc_key, &hs.instance_id),
        jwks_cache: Arc::new(JwksCache::default()),
        refresh_locks: Arc::new(RefreshLocks::default()),
        configured_enabled_ids,
    });

    let rt_mgmt = runtime.clone();
    let rt_reg = runtime.clone();
    let rt_exec = runtime.clone();
    let rt_maint = runtime.clone();

    let plugin = PluginBuilder::from_json(include_bytes!("../../plugin.json"))?
        .management(management_registration(), move |call| {
            handle_management(rt_mgmt.clone(), call)
        })?
        .on(methods::UPSTREAM_ADAPTER_REGISTER, move |_call| {
            let reg = build_adapter_registration(&rt_reg.configured_enabled_ids);
            async move { Ok(TypedReply::new(reg)) }
        })?
        .on(methods::UPSTREAM_ADAPTER_EXECUTE, move |call| {
            let rt = rt_exec.clone();
            async move {
                let settings = load_settings(&call.host, &rt.default_agent_from_cfg).await?;
                let (sender, stream) =
                    ResponseStream::channel(NonZeroUsize::new(64).expect("non-zero"));
                let host = call.host.clone();
                let secret_box = rt.secret_box.clone();
                let jwks_cache = rt.jwks_cache.clone();
                let refresh_locks = rt.refresh_locks.clone();
                let req = call.request;
                let payload = call.payload;
                tokio::spawn(async move {
                    gateway::run_upstream_stream(
                        host,
                        secret_box,
                        jwks_cache,
                        refresh_locks,
                        settings,
                        req,
                        payload,
                        sender,
                    )
                    .await;
                });
                Ok(TypedReply::new(Empty {}).with_stream(stream))
            }
        })?
        .on(methods::RECONCILE, move |call| {
            let rt = rt_maint.clone();
            async move {
                handle_maintenance(rt, call.host).await?;
                Ok(TypedReply::new(Empty {}))
            }
        })?
        .build()?;

    session.run(plugin).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn management_registration_exposes_all_siwc_routes() {
        let reg = management_registration();
        assert_eq!(reg.pages.len(), 1);
        assert_eq!(reg.pages[0].id, "cpr-siwc");
        for (m, p) in [
            ("GET", "api/bootstrap"),
            ("POST", "api/settings"),
            ("POST", "api/siwc/begin"),
            ("POST", "api/siwc/complete"),
            ("POST", "api/siwc/verify"),
            ("POST", "api/siwc/toggle"),
            ("POST", "api/siwc/refresh"),
            ("POST", "api/siwc/unbind"),
            ("POST", "api/adapter/sync"),
        ] {
            assert!(
                reg.routes.iter().any(|r| r.method == m && r.path == p),
                "missing route {m} {p}"
            );
        }
    }

    #[test]
    fn adapter_registration_is_stateless_and_reads_configuration_snapshot() {
        assert!(build_adapter_registration(&[]).adapters.is_empty());
        let parsed = parse_configured_enabled_ids(&json!({
            "enabledAccountIds": ["acct_b", " ", "acct_a", "acct_b"]
        }));
        assert_eq!(parsed, vec!["acct_a", "acct_b"]);
        let reg = build_adapter_registration(&parsed);
        assert_eq!(reg.adapters.len(), 1);
        assert_eq!(reg.adapters[0].id, "openai-siwc");
        assert_eq!(reg.adapters[0].account_ids, vec!["acct_a", "acct_b"]);
    }
}
