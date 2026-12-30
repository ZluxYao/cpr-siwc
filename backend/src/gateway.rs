//! SIWC Responses 协议清洗、纯白名单头组装与 SSE → CPR UpstreamAdapterEvent (GPE2) 增量流转码

use crate::{
    crypto::SecretBox,
    host::now_ms,
    siwc::{
        JwksCache, SIWC_NOT_ELIGIBLE_CODE, SIWC_RESPONSES_URL, ensure_fresh_access_token,
        extract_api_error, is_siwc_eligibility_error_obj, is_siwc_eligibility_rejection,
        read_all_bounded, user_agent_for,
    },
    store::{Eligibility, PluginSettings, RefreshLocks, get_slot, put_slot},
};
use gateway_plugin_sdk::{
    call::{
        host::{AccountHttpRequest, HttpRequest},
        model::{
            CanonicalEvent, ContentKind, ExecutionEvent, FinishReason, Usage, WireEvent,
            WirePayload, facts::ResponseObservation,
        },
        upstream_adapter::{
            UpstreamAdapterEvent, UpstreamAdapterRequest, UpstreamFailure, UpstreamFailureKind,
        },
    },
    client::{HostClient, StreamSender},
};
use ring::digest::{SHA256, digest};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// SIWC 不支持的通用及非 HTTP-SSE 字段（综合 ranxi2001 / zuchengchen / CLIProxyAPI / CPR 旧版实测清单）
const SIWC_UNSUPPORTED_FIELDS: &[&str] = &[
    "background",
    "conversation",
    "previous_response_id",
    "max_output_tokens",
    "max_completion_tokens",
    "max_tool_calls",
    "metadata",
    "moderation",
    "multi_agent",
    "prompt",
    "prompt_cache_retention",
    "prompt_cache_options",
    "safety_identifier",
    "temperature",
    "top_logprobs",
    "top_p",
    "truncation",
    "user",
    "client_metadata",
    "generate",
    "stream_options",
];

fn is_internal_metadata_event(event_type: &str) -> bool {
    matches!(
        event_type.trim(),
        "response.metadata" | "codex.response.metadata" | "responsesapi.websocket_timing"
    )
}

fn normalize_local_tool(tool: &mut Map<String, Value>) {
    if tool.get("type").and_then(Value::as_str) == Some("function")
        && let Some(nested) = tool.remove("function").and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
    {
        for key in ["name", "description", "parameters", "strict"] {
            if !tool.contains_key(key)
                && let Some(val) = nested.get(key)
            {
                tool.insert(key.into(), val.clone());
            }
        }
    }
    let has_desc = tool
        .get("description")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if !has_desc {
        let fallback = tool
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Function tool")
            .to_owned();
        tool.insert("description".into(), Value::String(fallback));
    }
}

/// 按 `(client_key_id, account_id, raw)` 派生确定性 UUID，既保持同租户同账号 Prompt Cache 命中，又彻底隔离跨租户/跨账号缓存键
pub fn derive_isolated_uuid(
    scope: &str,
    client_key_id: &str,
    account_id: &str,
    raw: &str,
) -> String {
    let input = format!("cpr-siwc:{scope}:{client_key_id}:{account_id}:{raw}");
    let d = digest(&SHA256, input.as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&d.as_ref()[..16]);
    b[6] = (b[6] & 0x0f) | 0x50;
    b[8] = (b[8] & 0x3f) | 0x80;
    Uuid::from_bytes(b).to_string()
}

/// 清洗并规范化 Responses 请求体为 SIWC HTTP SSE 格式，并应用 CPR 路由模型名与租户缓存键隔离
pub fn normalize_siwc_request_body(
    body: &[u8],
    upstream_model: Option<&str>,
    client_key_id: &str,
    account_id: &str,
) -> Result<Vec<u8>, UpstreamFailure> {
    let mut value: Value = serde_json::from_slice(body).map_err(|_| UpstreamFailure {
        kind: UpstreamFailureKind::InvalidRequest,
        error_type: Some("invalid_request_error".into()),
        status: Some(400),
        retry_after_ms: None,
        message: "Invalid Responses JSON body for SIWC".into(),
        code: Some("invalid_request".into()),
    })?;
    let Some(payload) = value.as_object_mut() else {
        return Err(UpstreamFailure {
            kind: UpstreamFailureKind::InvalidRequest,
            error_type: Some("invalid_request_error".into()),
            status: Some(400),
            retry_after_ms: None,
            message: "Responses body must be a JSON object".into(),
            code: Some("invalid_request".into()),
        });
    };

    if payload.get("background") == Some(&Value::Bool(true)) {
        return Err(UpstreamFailure {
            kind: UpstreamFailureKind::InvalidRequest,
            error_type: Some("invalid_request_error".into()),
            status: Some(400),
            retry_after_ms: None,
            message: "Sign in with ChatGPT does not support background responses.".into(),
            code: Some("unsupported_parameter".into()),
        });
    }

    for key in SIWC_UNSUPPORTED_FIELDS {
        payload.remove(*key);
    }
    if let Some(model) = upstream_model.map(str::trim).filter(|s| !s.is_empty()) {
        payload.insert("model".into(), Value::String(model.to_owned()));
    }
    if let Some(cache_key) = payload
        .get("prompt_cache_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    {
        payload.insert(
            "prompt_cache_key".into(),
            Value::String(derive_isolated_uuid(
                "prompt_cache_key",
                client_key_id,
                account_id,
                &cache_key,
            )),
        );
    }
    payload.insert("store".into(), Value::Bool(false));
    payload.insert("stream".into(), Value::Bool(true));

    // 提升扁平 reasoning_effort → reasoning.effort
    if let Some(raw_effort) = payload.remove("reasoning_effort")
        && let Some(effort) = raw_effort.as_str().map(str::trim).filter(|s| !s.is_empty())
    {
        let reasoning = payload
            .entry("reasoning")
            .or_insert_with(|| Value::Object(Map::new()));
        if !reasoning.is_object() {
            *reasoning = Value::Object(Map::new());
        }
        if let Some(map) = reasoning.as_object_mut() {
            map.insert("effort".into(), Value::String(effort.to_owned()));
        }
    }

    if payload
        .get("instructions")
        .and_then(Value::as_str)
        .is_some_and(|s| s.trim().is_empty())
    {
        payload.remove("instructions");
    }

    // 规范化 input（string → message array、提升 configuration_update、system → developer、input_audio）
    if let Some(Value::String(text)) = payload.get("input").cloned() {
        payload.insert(
            "input".into(),
            json!([{ "type": "message", "role": "user", "content": text }]),
        );
    } else if !payload.contains_key("input") || payload["input"].is_null() {
        payload.insert("input".into(), Value::Array(vec![]));
    }

    let mut lifted_effort: Option<Value> = None;
    if let Some(Value::Array(items)) = payload.get_mut("input") {
        let mut kept = Vec::with_capacity(items.len());
        for mut item in items.drain(..) {
            if let Some(obj) = item.as_object_mut() {
                if obj.get("type").and_then(Value::as_str) == Some("configuration_update") {
                    if let Some(effort) = obj
                        .get("reasoning")
                        .and_then(|r| r.get("effort"))
                        .filter(|v| !v.is_null())
                    {
                        lifted_effort = Some(effort.clone());
                    }
                    continue;
                }
                if obj.get("role").and_then(Value::as_str) == Some("system") {
                    obj.insert("role".into(), json!("developer"));
                }
            }
            kept.push(item);
        }
        *items = kept;
    }
    if let Some(effort) = lifted_effort {
        let reasoning = payload
            .entry("reasoning")
            .or_insert_with(|| Value::Object(Map::new()));
        if !reasoning.is_object() {
            *reasoning = Value::Object(Map::new());
        }
        if let Some(map) = reasoning.as_object_mut() {
            map.insert("effort".into(), effort);
        }
    }

    // 规范化 tools（ranxi2001/zuchengchen：function/custom 归入 namespace="functions"，放行 web_search）
    if let Some(Value::Array(tools)) = payload.remove("tools") {
        let mut local_tools: Vec<Value> = Vec::new();
        let mut grouped: Vec<Value> = Vec::with_capacity(tools.len());
        for mut raw in tools {
            let Some(obj) = raw.as_object_mut() else {
                return Err(UpstreamFailure {
                    kind: UpstreamFailureKind::InvalidRequest,
                    error_type: Some("invalid_request_error".into()),
                    status: Some(400),
                    retry_after_ms: None,
                    message: "Invalid tool declaration for SIWC".into(),
                    code: Some("invalid_tool".into()),
                });
            };
            match obj.get("type").and_then(Value::as_str).unwrap_or_default() {
                "function" | "custom" => {
                    normalize_local_tool(obj);
                    local_tools.push(raw);
                }
                "namespace" => {
                    if let Some(Value::Array(children)) = obj.get_mut("tools") {
                        for child in children.iter_mut() {
                            let Some(cobj) = child.as_object_mut() else {
                                return Err(unsupported_tool_error());
                            };
                            if !matches!(
                                cobj.get("type").and_then(Value::as_str),
                                Some("function" | "custom")
                            ) {
                                return Err(unsupported_tool_error());
                            }
                            normalize_local_tool(cobj);
                        }
                    }
                    let has_desc = obj
                        .get("description")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty());
                    if !has_desc {
                        let ns = obj
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("functions");
                        obj.insert(
                            "description".into(),
                            json!(format!("Tools in {ns} namespace")),
                        );
                    }
                    grouped.push(raw);
                }
                "web_search" | "web_search_preview" | "web_search_preview_2025_03_11" => {
                    grouped.push(raw);
                }
                _ => return Err(unsupported_tool_error()),
            }
        }
        if !local_tools.is_empty() {
            let mut merged = false;
            for item in &mut grouped {
                if let Some(ns) = item.as_object_mut()
                    && ns.get("type").and_then(Value::as_str) == Some("namespace")
                    && ns.get("name").and_then(Value::as_str) == Some("functions")
                {
                    let arr = ns
                        .entry("tools")
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Some(children) = arr.as_array_mut() {
                        children.append(&mut local_tools);
                        merged = true;
                        break;
                    }
                }
            }
            if !merged {
                grouped.push(json!({
                    "type": "namespace",
                    "name": "functions",
                    "description": "Function tools",
                    "tools": local_tools,
                }));
            }
        }
        payload.insert("tools".into(), Value::Array(grouped));
    }

    serde_json::to_vec(&value).map_err(|_| UpstreamFailure {
        kind: UpstreamFailureKind::InvalidRequest,
        error_type: None,
        status: Some(400),
        retry_after_ms: None,
        message: "Failed to serialize SIWC request".into(),
        code: None,
    })
}

fn unsupported_tool_error() -> UpstreamFailure {
    UpstreamFailure {
        kind: UpstreamFailureKind::Unsupported,
        error_type: Some("invalid_request_error".into()),
        status: Some(400),
        retry_after_ms: None,
        message: "SIWC does not support this hosted tool; switch account back to Codex OAuth or use function/custom tools.".into(),
        code: Some("OPENAI_SIWC_UNSUPPORTED_TOOL".into()),
    }
}

/// 纯白名单重建 SIWC 出站 HTTP 头（零 ChatGPT-Account-Id / Cookie / Codex 特征头泄露，session_id 按租户与账号隔离）
pub fn build_siwc_headers(
    access_token: &str,
    agent_name: &str,
    client_key_id: &str,
    account_id: &str,
    incoming_headers: &[(String, Vec<u8>)],
) -> Vec<(String, Vec<u8>)> {
    let mut headers = vec![
        (
            "authorization".into(),
            format!("Bearer {}", access_token.trim()).into_bytes(),
        ),
        ("content-type".into(), b"application/json".to_vec()),
        ("accept".into(), b"text/event-stream".to_vec()),
        ("user-agent".into(), user_agent_for(agent_name).into_bytes()),
        (
            "x-client-request-id".into(),
            Uuid::new_v4().to_string().into_bytes(),
        ),
    ];
    // 仅当客户端唯一传入合法 session_id 时按 (client_key_id, account_id) 隔离派生后透传，防止跨租户缓存串号
    let mut session_vals = incoming_headers.iter().filter(|(k, _)| {
        k.eq_ignore_ascii_case("session_id") || k.eq_ignore_ascii_case("session-id")
    });
    if let (Some((_, val)), None) = (session_vals.next(), session_vals.next())
        && let Ok(s) = std::str::from_utf8(val)
        && !s.is_empty()
        && s.len() <= 256
        && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
    {
        let isolated = derive_isolated_uuid("session_id", client_key_id, account_id, s);
        headers.push(("session_id".into(), isolated.into_bytes()));
    }
    headers
}

#[derive(Debug, Default)]
pub struct SseFrameParser {
    buf: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSseFrame {
    pub event: Option<String>,
    pub data: String,
    pub id: Option<String>,
    pub retry: Option<u64>,
}

impl SseFrameParser {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<ParsedSseFrame> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some((end, sep_len)) = find_sse_delimiter(&self.buf) {
            let block = self.buf[..end].to_vec();
            self.buf.drain(..end + sep_len);
            if let Some(frame) = parse_sse_block(&block) {
                out.push(frame);
            }
        }
        out
    }

    pub fn finish(&mut self) -> Option<ParsedSseFrame> {
        if self.buf.is_empty() {
            return None;
        }
        let block = std::mem::take(&mut self.buf);
        parse_sse_block(&block)
    }
}

fn find_sse_delimiter(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i + 1 < buf.len() {
        if buf[i] == b'\n' && buf[i + 1] == b'\n' {
            return Some((i, 2));
        }
        if i + 3 < buf.len()
            && buf[i] == b'\r'
            && buf[i + 1] == b'\n'
            && buf[i + 2] == b'\r'
            && buf[i + 3] == b'\n'
        {
            return Some((i, 4));
        }
        i += 1;
    }
    None
}

fn parse_sse_block(block: &[u8]) -> Option<ParsedSseFrame> {
    let text = std::str::from_utf8(block).ok()?;
    let mut event: Option<String> = None;
    let mut id: Option<String> = None;
    let mut retry: Option<u64> = None;
    let mut data_lines: Vec<&str> = Vec::new();
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let (field, val) = match line.split_once(':') {
            Some((k, v)) => (k, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => event = Some(val.to_owned()),
            "data" => data_lines.push(val),
            "id" => id = Some(val.to_owned()),
            "retry" => retry = val.parse::<u64>().ok(),
            _ => {}
        }
    }
    if data_lines.is_empty() {
        return None;
    }
    Some(ParsedSseFrame {
        event,
        data: data_lines.join("\n"),
        id,
        retry,
    })
}

fn sanitize_bounded(raw: &str, max_bytes: usize) -> Option<String> {
    let cleaned: String = raw.trim().chars().filter(|c| !c.is_control()).collect();
    if cleaned.is_empty() {
        return None;
    }
    if cleaned.len() <= max_bytes {
        return Some(cleaned);
    }
    let mut out = String::new();
    for ch in cleaned.chars() {
        if out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    (!out.is_empty()).then_some(out)
}

fn sanitize_http_version(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "HTTP/0.9" | "0.9" => "HTTP/0.9".into(),
        "HTTP/1.0" | "HTTP/1" | "1.0" => "HTTP/1.0".into(),
        "HTTP/1.1" | "1.1" => "HTTP/1.1".into(),
        "HTTP/2" | "HTTP/2.0" | "2" | "2.0" => "HTTP/2".into(),
        "HTTP/3" | "HTTP/3.0" | "3" | "3.0" => "HTTP/3".into(),
        _ => "unknown".into(),
    }
}

fn sanitize_failure(mut f: UpstreamFailure) -> UpstreamFailure {
    const MAX_RETRY_AFTER_MS: u64 = 24 * 60 * 60 * 1000;
    f.code = f.code.and_then(|c| sanitize_bounded(&c, 256));
    f.error_type = f.error_type.and_then(|t| sanitize_bounded(&t, 256));
    f.status = f.status.filter(|s| (400..=599).contains(s));
    f.retry_after_ms = f.retry_after_ms.map(|d| d.min(MAX_RETRY_AFTER_MS));
    if f.message.trim().is_empty() {
        f.message = "SIWC upstream request failed".into();
    }
    f
}

/// 将 Responses SSE 帧映射为符合 CPR `EventSequenceValidator` 约束的 `UpstreamAdapterEvent`
pub struct ResponsesEventMapper {
    fallback_id: String,
    fallback_model: String,
    started_id: Option<String>,
    model: Option<String>,
    added_contents: BTreeMap<u32, ContentKind>,
    tool_call_ids: BTreeMap<u32, (String, Option<String>)>,
    seen_tool_args: BTreeSet<u32>,
    completed: bool,
}

impl ResponsesEventMapper {
    pub fn new(upstream_model: &str) -> Self {
        let safe_model = sanitize_bounded(upstream_model, 256).unwrap_or_else(|| "openai".into());
        Self {
            fallback_id: format!("resp_siwc_{}", Uuid::new_v4().simple()),
            fallback_model: safe_model.clone(),
            started_id: None,
            model: Some(safe_model),
            added_contents: BTreeMap::new(),
            tool_call_ids: BTreeMap::new(),
            seen_tool_args: BTreeSet::new(),
            completed: false,
        }
    }

    pub fn is_completed(&self) -> bool {
        self.completed
    }

    fn ensure_started(
        &mut self,
        facts: &mut Vec<CanonicalEvent>,
        id: Option<&str>,
        model: Option<&str>,
    ) {
        if let Some(m) = model.and_then(|s| sanitize_bounded(s, 256)) {
            self.model = Some(m);
        }
        if self.started_id.is_none() {
            let chosen = id
                .and_then(|s| sanitize_bounded(s, 512))
                .unwrap_or_else(|| self.fallback_id.clone());
            self.started_id = Some(chosen.clone());
            facts.push(CanonicalEvent::Started {
                id: chosen,
                model: self.model.clone(),
            });
        }
    }

    /// 保证目标 `index` 已以相同 `ContentKind` 注册；若冲突则返回 `false` 防止触发 CPR 序列校验断流
    fn ensure_content(
        &mut self,
        facts: &mut Vec<CanonicalEvent>,
        index: u32,
        kind: ContentKind,
    ) -> bool {
        match self.added_contents.get(&index) {
            Some(existing) => *existing == kind,
            None => {
                self.added_contents.insert(index, kind);
                facts.push(CanonicalEvent::ContentAdded { index, kind });
                true
            }
        }
    }

    pub fn map_frame(
        &mut self,
        frame: ParsedSseFrame,
        initial_obs: Option<ResponseObservation>,
    ) -> Result<Option<UpstreamAdapterEvent>, (UpstreamFailure, bool)> {
        if self.completed {
            return Ok(None);
        }
        if frame.data.trim() == "[DONE]" {
            return Ok(None);
        }
        let Ok(data) = serde_json::from_str::<Value>(&frame.data) else {
            return Ok(None);
        };
        let ev_type = frame
            .event
            .as_deref()
            .or_else(|| data["type"].as_str())
            .unwrap_or_default()
            .to_owned();
        if is_internal_metadata_event(&ev_type) {
            return Ok(None);
        }

        // 流内错误 / response.failed
        if ev_type == "error" || ev_type == "response.failed" {
            let err_obj = if ev_type == "response.failed" {
                &data["response"]["error"]
            } else if data["error"].is_object() {
                &data["error"]
            } else {
                &data
            };
            let code = err_obj["code"]
                .as_str()
                .or_else(|| err_obj["type"].as_str())
                .map(str::to_owned);
            let msg = err_obj["message"]
                .as_str()
                .unwrap_or("SIWC upstream stream error")
                .to_owned();
            let is_ineligible = is_siwc_eligibility_error_obj(err_obj, None);
            let kind = classify_error_code(code.as_deref(), None, is_ineligible);
            return Err((
                UpstreamFailure {
                    kind,
                    error_type: err_obj["type"].as_str().map(str::to_owned),
                    status: None,
                    retry_after_ms: None,
                    message: msg,
                    code,
                },
                is_ineligible,
            ));
        }

        let mut facts = Vec::new();
        let mut obs = initial_obs;

        match ev_type.as_str() {
            "response.created" | "response.in_progress" => {
                let id = data["response"]["id"].as_str();
                let model = data["response"]["model"].as_str();
                self.ensure_started(&mut facts, id, model);
                if let Some(tier) = data["response"]["service_tier"]
                    .as_str()
                    .and_then(|s| sanitize_bounded(s, 64))
                {
                    obs.get_or_insert_with(|| ResponseObservation::new("http_sse"))
                        .service_tier = Some(tier);
                }
            }
            "response.output_item.added" => {
                self.ensure_started(&mut facts, None, None);
                let idx = data["output_index"].as_u64().unwrap_or(0) as u32;
                let item = &data["item"];
                match item["type"].as_str().unwrap_or_default() {
                    "reasoning" => {
                        self.ensure_content(&mut facts, idx, ContentKind::Reasoning);
                    }
                    "message" => {
                        self.ensure_content(&mut facts, idx, ContentKind::Text);
                    }
                    "function_call" | "custom_tool_call" => {
                        let cid = item["call_id"]
                            .as_str()
                            .or_else(|| item["id"].as_str())
                            .and_then(|s| sanitize_bounded(s, 512))
                            .unwrap_or_else(|| format!("call_{idx}"));
                        let name = item["name"].as_str().and_then(|s| sanitize_bounded(s, 512));
                        self.tool_call_ids.insert(idx, (cid.clone(), name.clone()));
                        if self.ensure_content(&mut facts, idx, ContentKind::ToolCall) {
                            let initial_args = item["arguments"]
                                .as_str()
                                .or_else(|| item["input"].as_str())
                                .unwrap_or_default()
                                .to_owned();
                            if !initial_args.is_empty() {
                                self.seen_tool_args.insert(idx);
                            }
                            facts.push(CanonicalEvent::ToolCallDelta {
                                index: idx,
                                id: cid,
                                name,
                                arguments: initial_args,
                            });
                        }
                    }
                    _ => {}
                }
            }
            "response.output_text.delta" | "response.refusal.delta" => {
                self.ensure_started(&mut facts, None, None);
                let idx = data["output_index"].as_u64().unwrap_or(0) as u32;
                if self.ensure_content(&mut facts, idx, ContentKind::Text)
                    && let Some(delta) = data["delta"].as_str()
                    && !delta.is_empty()
                {
                    facts.push(CanonicalEvent::TextDelta {
                        index: idx,
                        text: delta.to_owned(),
                    });
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                self.ensure_started(&mut facts, None, None);
                let idx = data["output_index"].as_u64().unwrap_or(0) as u32;
                if self.ensure_content(&mut facts, idx, ContentKind::Reasoning)
                    && let Some(delta) = data["delta"].as_str()
                    && !delta.is_empty()
                {
                    facts.push(CanonicalEvent::ReasoningDelta {
                        index: idx,
                        text: delta.to_owned(),
                    });
                }
            }
            "response.function_call_arguments.delta" | "response.custom_tool_call_input.delta" => {
                self.ensure_started(&mut facts, None, None);
                let idx = data["output_index"].as_u64().unwrap_or(0) as u32;
                if self.ensure_content(&mut facts, idx, ContentKind::ToolCall)
                    && let Some(delta) = data["delta"].as_str()
                    && !delta.is_empty()
                {
                    self.seen_tool_args.insert(idx);
                    let (cid, name) = self.tool_call_ids.get(&idx).cloned().unwrap_or_else(|| {
                        let fallback = data["item_id"]
                            .as_str()
                            .and_then(|s| sanitize_bounded(s, 512))
                            .unwrap_or_else(|| format!("call_{idx}"));
                        (fallback, None)
                    });
                    facts.push(CanonicalEvent::ToolCallDelta {
                        index: idx,
                        id: cid,
                        name,
                        arguments: delta.to_owned(),
                    });
                }
            }
            "response.function_call_arguments.done" | "response.custom_tool_call_input.done" => {
                self.ensure_started(&mut facts, None, None);
                let idx = data["output_index"].as_u64().unwrap_or(0) as u32;
                if !self.seen_tool_args.contains(&idx)
                    && self.ensure_content(&mut facts, idx, ContentKind::ToolCall)
                    && let Some(full_args) = data["arguments"]
                        .as_str()
                        .or_else(|| data["input"].as_str())
                    && !full_args.is_empty()
                {
                    self.seen_tool_args.insert(idx);
                    let (cid, name) = self.tool_call_ids.get(&idx).cloned().unwrap_or_else(|| {
                        let fallback = data["item_id"]
                            .as_str()
                            .and_then(|s| sanitize_bounded(s, 512))
                            .unwrap_or_else(|| format!("call_{idx}"));
                        (fallback, None)
                    });
                    facts.push(CanonicalEvent::ToolCallDelta {
                        index: idx,
                        id: cid,
                        name,
                        arguments: full_args.to_owned(),
                    });
                }
            }
            "response.completed" | "response.incomplete" => {
                let resp_obj = &data["response"];
                let id = resp_obj["id"].as_str();
                let model = resp_obj["model"].as_str();
                self.ensure_started(&mut facts, id, model);
                if let Some(tier) = resp_obj["service_tier"]
                    .as_str()
                    .and_then(|s| sanitize_bounded(s, 64))
                {
                    obs.get_or_insert_with(|| ResponseObservation::new("http_sse"))
                        .service_tier = Some(tier);
                }
                if let Some(u) = parse_responses_usage(&resp_obj["usage"]) {
                    facts.push(CanonicalEvent::Usage { usage: u });
                }
                let reason = if ev_type == "response.incomplete" {
                    match resp_obj["incomplete_details"]["reason"].as_str() {
                        Some("max_output_tokens") => FinishReason::Length,
                        Some("content_filter") => FinishReason::ContentFilter,
                        _ => FinishReason::Other,
                    }
                } else if !self.tool_call_ids.is_empty() {
                    FinishReason::ToolCall
                } else {
                    FinishReason::Stop
                };
                let final_id = self
                    .started_id
                    .clone()
                    .unwrap_or_else(|| self.fallback_id.clone());
                facts.push(CanonicalEvent::Completed {
                    id: final_id,
                    model: self
                        .model
                        .clone()
                        .or_else(|| Some(self.fallback_model.clone())),
                    reason,
                });
                self.completed = true;
            }
            _ => {}
        }

        let wire = WireEvent {
            protocol: "openai".into(),
            payload: WirePayload::Json {
                event: frame.event.or(if ev_type.is_empty() {
                    None
                } else {
                    Some(ev_type)
                }),
                data,
                id: frame.id,
                retry: frame.retry,
                raw_sse: None,
            },
        };
        Ok(Some(UpstreamAdapterEvent {
            event: ExecutionEvent {
                facts,
                wire: Some(wire),
                host: None,
            },
            observation: obs,
            continuation: None,
            failure: None,
        }))
    }
}

fn parse_responses_usage(u: &Value) -> Option<Usage> {
    if !u.is_object() {
        return None;
    }
    let input_tokens = u["input_tokens"].as_u64();
    let output_tokens = u["output_tokens"].as_u64();
    let cached_tokens = u["input_tokens_details"]["cached_tokens"].as_u64();
    let reasoning_tokens = u["output_tokens_details"]["reasoning_tokens"].as_u64();
    let total_tokens = u["total_tokens"].as_u64();
    if input_tokens.is_none() && output_tokens.is_none() && total_tokens.is_none() {
        return None;
    }
    Some(Usage {
        input_tokens,
        output_tokens,
        cached_tokens,
        cache_write_tokens: None,
        reasoning_tokens,
        image_input_tokens: None,
        image_output_tokens: None,
        total_tokens,
    })
}

fn classify_error_code(
    code: Option<&str>,
    status: Option<u16>,
    is_ineligible: bool,
) -> UpstreamFailureKind {
    if is_ineligible {
        return UpstreamFailureKind::PermissionDenied;
    }
    if let Some(c) = code {
        let lower = c.to_ascii_lowercase();
        if lower.contains("rate_limit") {
            return UpstreamFailureKind::RateLimited;
        }
        if lower.contains("quota") || lower.contains("insufficient") {
            return UpstreamFailureKind::QuotaExhausted;
        }
        if lower.contains("invalid") || lower.contains("unsupported") {
            return UpstreamFailureKind::InvalidRequest;
        }
    }
    match status {
        Some(400 | 422) => UpstreamFailureKind::InvalidRequest,
        // SIWC 401 不返回 Unauthorized，避免 CPR 误将底层健康的 Codex OAuth 账号标记为 CredentialExpired
        Some(401) => UpstreamFailureKind::Unavailable,
        Some(403) => UpstreamFailureKind::PermissionDenied,
        Some(429) => UpstreamFailureKind::RateLimited,
        Some(408 | 504) => UpstreamFailureKind::Timeout,
        Some(500..=599) => UpstreamFailureKind::Unavailable,
        _ => UpstreamFailureKind::Unavailable,
    }
}

fn parse_retry_after_ms(headers: &[(String, Vec<u8>)]) -> Option<u64> {
    let raw = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
        .and_then(|(_, v)| std::str::from_utf8(v).ok())
        .map(str::trim)?;
    raw.parse::<u64>().ok().map(|s| s.saturating_mul(1000))
}

fn header_string(headers: &[(String, Vec<u8>)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| std::str::from_utf8(v).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

async fn send_failure(
    sender: &StreamSender,
    failure: UpstreamFailure,
    obs: Option<ResponseObservation>,
) {
    let ev = UpstreamAdapterEvent {
        event: ExecutionEvent::default(),
        observation: obs,
        continuation: None,
        failure: Some(sanitize_failure(failure)),
    };
    if let Ok(bytes) = ev.encode() {
        let _ = sender.send(bytes).await;
    }
}

/// 推理热路径仅快速更新槽位标红与停用（不在此触发实例自重启，由后台 maintenance 漂移检测安全重同步）
async fn mark_account_ineligible(host: &HostClient, account_id: &str, message: &str) {
    if let Ok(Some((mut slot, ver))) = get_slot(host, account_id).await {
        slot.eligibility = Eligibility::Ineligible;
        slot.eligibility_error = Some(message.to_owned());
        slot.enabled = false;
        let now = now_ms();
        slot.checked_at_ms = Some(now);
        slot.updated_at_ms = now;
        let _ = put_slot(host, &slot, Some(ver)).await;
    }
}

async fn record_siwc_auth_error(host: &HostClient, account_id: &str, message: &str) {
    if let Ok(Some((mut slot, ver))) = get_slot(host, account_id).await {
        slot.last_refresh_error = Some(message.to_owned());
        slot.updated_at_ms = now_ms();
        let _ = put_slot(host, &slot, Some(ver)).await;
    }
}

/// `upstream_adapter.execute` 后台流式执行入口
#[allow(clippy::too_many_arguments)]
pub async fn run_upstream_stream(
    host: HostClient,
    secret_box: SecretBox,
    jwks_cache: std::sync::Arc<JwksCache>,
    refresh_locks: std::sync::Arc<RefreshLocks>,
    settings: PluginSettings,
    request: UpstreamAdapterRequest,
    raw_body: Vec<u8>,
    sender: StreamSender,
) {
    let normalized = match normalize_siwc_request_body(
        &raw_body,
        Some(&request.upstream_model),
        &request.client_key_id,
        &request.account_id,
    ) {
        Ok(b) => b,
        Err(failure) => {
            send_failure(&sender, failure, None).await;
            return;
        }
    };

    let (mut slot, mut tokens) = match ensure_fresh_access_token(
        &host,
        &secret_box,
        &jwks_cache,
        &refresh_locks,
        &settings,
        &request.account_id,
        request.credential_revision,
        false,
    )
    .await
    {
        Ok(pair) => pair,
        Err(err) => {
            // send_state 为 NotSent，不标记底层 OA 账号故障，让 CPR 安全切换其他账号
            send_failure(
                &sender,
                UpstreamFailure {
                    kind: UpstreamFailureKind::Unavailable,
                    error_type: Some("authentication_error".into()),
                    status: Some(503),
                    retry_after_ms: None,
                    message: err.message,
                    code: Some("siwc_token_unavailable".into()),
                },
                None,
            )
            .await;
            return;
        }
    };

    if !slot.enabled || slot.eligibility == Eligibility::Ineligible {
        send_failure(
            &sender,
            UpstreamFailure {
                kind: UpstreamFailureKind::Unavailable,
                error_type: Some("permission_error".into()),
                status: Some(503),
                retry_after_ms: None,
                message: "该账号的 SIWC 通道已停用或资格不可用，等待适配器同步后回落原生 OA".into(),
                code: Some("siwc_slot_disabled".into()),
            },
            None,
        )
        .await;
        return;
    }

    let mut resp = {
        let mut attempt = 0u8;
        loop {
            let headers = build_siwc_headers(
                &tokens.access_token,
                &slot.agent_name,
                &request.client_key_id,
                &request.account_id,
                &request.headers,
            );
            match host
                .account_http(
                    AccountHttpRequest {
                        account_id: request.account_id.clone(),
                        credential_revision: request.credential_revision,
                        request: HttpRequest {
                            method: "POST".into(),
                            url: SIWC_RESPONSES_URL.into(),
                            headers,
                        },
                    },
                    normalized.clone(),
                )
                .await
            {
                Ok(mut r) if r.status == 401 && attempt == 0 => {
                    let _ = r.body.close().await;
                    attempt = 1;
                    match ensure_fresh_access_token(
                        &host,
                        &secret_box,
                        &jwks_cache,
                        &refresh_locks,
                        &settings,
                        &request.account_id,
                        request.credential_revision,
                        true,
                    )
                    .await
                    {
                        Ok((next_slot, next_tokens)) => {
                            slot = next_slot;
                            tokens = next_tokens;
                            continue;
                        }
                        Err(err) => {
                            send_failure(
                                &sender,
                                UpstreamFailure {
                                    kind: UpstreamFailureKind::Unavailable,
                                    error_type: Some("authentication_error".into()),
                                    status: Some(401),
                                    retry_after_ms: None,
                                    message: format!("SIWC 401 后强刷令牌失败：{}", err.message),
                                    code: Some("siwc_auth_rejected".into()),
                                },
                                None,
                            )
                            .await;
                            return;
                        }
                    }
                }
                Ok(r) => break r,
                Err(err) => {
                    send_failure(
                        &sender,
                        UpstreamFailure {
                            kind: UpstreamFailureKind::Unavailable,
                            error_type: None,
                            status: None,
                            retry_after_ms: None,
                            message: format!("SIWC 上游连接失败：{}", err.message),
                            code: Some("siwc_transport_error".into()),
                        },
                        None,
                    )
                    .await;
                    return;
                }
            }
        }
    };

    let mut initial_obs = ResponseObservation::new("http_sse");
    initial_obs.http_version = Some(sanitize_http_version(&resp.http_version));
    initial_obs.status_code = Some(resp.status).filter(|s| (100..=599).contains(s));
    initial_obs.request_id = header_string(&resp.headers, "x-request-id");

    if !(200..300).contains(&resp.status) {
        let retry_after_ms = parse_retry_after_ms(&resp.headers);
        let err_body = read_all_bounded(&mut resp.body, 64 * 1024)
            .await
            .unwrap_or_default();
        let (code, message) = extract_api_error(&err_body);
        let is_ineligible = is_siwc_eligibility_rejection(Some(resp.status), &err_body);
        if is_ineligible {
            mark_account_ineligible(
                &host,
                &request.account_id,
                &format!("HTTP {} · {SIWC_NOT_ELIGIBLE_CODE}：{message}", resp.status),
            )
            .await;
        } else if resp.status == 401 {
            record_siwc_auth_error(
                &host,
                &request.account_id,
                &format!("HTTP 401（强刷重试后仍被拒绝）：{message}"),
            )
            .await;
        }
        let kind = classify_error_code(code.as_deref(), Some(resp.status), is_ineligible);
        send_failure(
            &sender,
            UpstreamFailure {
                kind,
                error_type: None,
                status: Some(resp.status),
                retry_after_ms,
                message,
                code,
            },
            Some(initial_obs),
        )
        .await;
        return;
    }

    let mut parser = SseFrameParser::default();
    let mut mapper = ResponsesEventMapper::new(&request.upstream_model);
    let mut pending_obs = Some(initial_obs);

    loop {
        match resp.body.read().await {
            Ok(Some(chunk)) => {
                for frame in parser.push(&chunk) {
                    match mapper.map_frame(frame, pending_obs.take()) {
                        Ok(Some(ev)) => {
                            if let Ok(encoded) = ev.encode()
                                && sender.send(encoded).await.is_err()
                            {
                                let _ = resp.body.close().await;
                                return;
                            }
                        }
                        Ok(None) => {}
                        Err((failure, is_ineligible)) => {
                            let _ = resp.body.close().await;
                            if is_ineligible {
                                mark_account_ineligible(
                                    &host,
                                    &request.account_id,
                                    &format!("{SIWC_NOT_ELIGIBLE_CODE}：{}", failure.message),
                                )
                                .await;
                            }
                            send_failure(&sender, failure, pending_obs.take()).await;
                            return;
                        }
                    }
                    if mapper.is_completed() {
                        let _ = resp.body.close().await;
                        return;
                    }
                }
            }
            Ok(None) => {
                if let Some(frame) = parser.finish() {
                    match mapper.map_frame(frame, pending_obs.take()) {
                        Ok(Some(ev)) => {
                            if let Ok(encoded) = ev.encode() {
                                let _ = sender.send(encoded).await;
                            }
                        }
                        Ok(None) => {}
                        Err((failure, is_ineligible)) => {
                            if is_ineligible {
                                mark_account_ineligible(
                                    &host,
                                    &request.account_id,
                                    &format!("{SIWC_NOT_ELIGIBLE_CODE}：{}", failure.message),
                                )
                                .await;
                            }
                            send_failure(&sender, failure, pending_obs.take()).await;
                            return;
                        }
                    }
                }
                if !mapper.is_completed() {
                    send_failure(
                        &sender,
                        UpstreamFailure {
                            kind: UpstreamFailureKind::Protocol,
                            error_type: None,
                            status: None,
                            retry_after_ms: None,
                            message: "SIWC 上游响应流未返回 response.completed 即提前结束".into(),
                            code: Some("siwc_incomplete_stream".into()),
                        },
                        pending_obs.take(),
                    )
                    .await;
                }
                return;
            }
            Err(err) => {
                send_failure(
                    &sender,
                    UpstreamFailure {
                        kind: UpstreamFailureKind::Unavailable,
                        error_type: None,
                        status: None,
                        retry_after_ms: None,
                        message: format!("读取 SIWC 上游流失败：{}", err.message),
                        code: Some("siwc_stream_read_error".into()),
                    },
                    pending_obs.take(),
                )
                .await;
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_siwc_body_strips_19_fields_lifts_effort_and_groups_tools() {
        let raw = json!({
            "model": "gpt-5.4",
            "temperature": 0.7,
            "top_p": 0.9,
            "max_output_tokens": 2048,
            "previous_response_id": "resp_old",
            "reasoning_effort": "medium",
            "instructions": "   ",
            "input": [
                { "type": "message", "role": "system", "content": "sys" },
                { "type": "configuration_update", "reasoning": { "effort": "high" } },
                { "type": "message", "role": "user", "content": "hi" }
            ],
            "tools": [
                { "type": "function", "name": "get_weather", "parameters": {} },
                { "type": "web_search" }
            ]
        });
        let out_bytes = normalize_siwc_request_body(
            &serde_json::to_vec(&raw).unwrap(),
            Some("gpt-5.4-codex"),
            "key_1",
            "acct_1",
        )
        .ok()
        .unwrap();
        let out: Value = serde_json::from_slice(&out_bytes).unwrap();
        assert_eq!(out["model"], "gpt-5.4-codex");
        assert_eq!(out["store"], false);
        assert_eq!(out["stream"], true);
        assert!(out.get("temperature").is_none());
        assert!(out.get("top_p").is_none());
        assert!(out.get("previous_response_id").is_none());
        assert!(out.get("instructions").is_none());
        assert_eq!(out["reasoning"]["effort"], "high");
        assert_eq!(out["input"].as_array().unwrap().len(), 2);
        assert_eq!(out["input"][0]["role"], "developer");
        let tools = out["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["type"], "web_search");
        assert_eq!(tools[1]["type"], "namespace");
        assert_eq!(tools[1]["name"], "functions");
        assert_eq!(tools[1]["tools"][0]["name"], "get_weather");
        assert_eq!(tools[1]["tools"][0]["description"], "get_weather");
    }

    #[test]
    fn builds_clean_whitelist_headers_without_chatgpt_account_id() {
        let incoming = vec![
            ("chatgpt-account-id".into(), b"acct_leak".to_vec()),
            ("cookie".into(), b"session=secret".to_vec()),
            ("x-codex-version".into(), b"1.0".to_vec()),
            ("session_id".into(), b"sess-123".to_vec()),
        ];
        let headers = build_siwc_headers("siwc_tok", "CPR-SIWC", "key_a", "acct_1", &incoming);
        let headers_other_key =
            build_siwc_headers("siwc_tok", "CPR-SIWC", "key_b", "acct_1", &incoming);
        assert!(
            headers
                .iter()
                .any(|(k, v)| k == "authorization" && v == b"Bearer siwc_tok")
        );
        let s1 = headers
            .iter()
            .find(|(k, _)| k == "session_id")
            .map(|(_, v)| v.clone())
            .unwrap();
        let s2 = headers_other_key
            .iter()
            .find(|(k, _)| k == "session_id")
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_ne!(s1, b"sess-123".to_vec());
        assert_ne!(s1, s2);
        assert!(
            !headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("chatgpt-account-id")
                    || k.eq_ignore_ascii_case("cookie")
                    || k.eq_ignore_ascii_case("x-codex-version"))
        );
    }

    #[test]
    fn preserves_input_audio_and_isolates_prompt_cache_key() {
        let raw = json!({
            "model": "gpt-5.4",
            "prompt_cache_key": "shared-key",
            "generate": false,
            "stream_options": { "include_usage": true },
            "input": [{
                "type": "message",
                "role": "user",
                "content": [{ "type": "input_audio", "input_audio": { "data": "AAAA", "format": "wav" } }]
            }]
        });
        let b1 = normalize_siwc_request_body(
            &serde_json::to_vec(&raw).unwrap(),
            None,
            "key_1",
            "acct_1",
        )
        .ok()
        .unwrap();
        let b2 = normalize_siwc_request_body(
            &serde_json::to_vec(&raw).unwrap(),
            None,
            "key_2",
            "acct_1",
        )
        .ok()
        .unwrap();
        let v1: Value = serde_json::from_slice(&b1).unwrap();
        let v2: Value = serde_json::from_slice(&b2).unwrap();
        assert!(v1.get("generate").is_none());
        assert!(v1.get("stream_options").is_none());
        assert_eq!(v1["input"][0]["content"][0]["type"], "input_audio");
        assert_ne!(v1["prompt_cache_key"], "shared-key");
        assert_ne!(v1["prompt_cache_key"], v2["prompt_cache_key"]);
    }

    #[test]
    fn sanitizes_failure_bounds_http_version_and_done_fallback() {
        let f = sanitize_failure(UpstreamFailure {
            kind: UpstreamFailureKind::Unavailable,
            error_type: Some("x".repeat(400)),
            status: Some(302),
            retry_after_ms: Some(999_999_999),
            message: "".into(),
            code: Some("bad\ncode".into()),
        });
        assert!(f.status.is_none());
        assert_eq!(f.retry_after_ms, Some(24 * 60 * 60 * 1000));
        assert_eq!(f.error_type.as_deref().map(str::len), Some(256));
        assert_eq!(f.code.as_deref(), Some("badcode"));
        assert!(!f.message.is_empty());

        assert_eq!(sanitize_http_version("HTTP/2.0"), "HTTP/2");
        assert_eq!(sanitize_http_version("weird"), "unknown");

        // Tool call with arguments delivered only in .done (no .delta)
        let mut parser = SseFrameParser::default();
        let mut mapper = ResponsesEventMapper::new("gpt-5.4");
        let stream_bytes = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_3\",\"model\":\"gpt-5.4\",\"service_tier\":\"\"}}\n\n",
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_9\",\"name\":\"ping\",\"arguments\":\"\"}}\n\n",
            "event: response.function_call_arguments.done\n",
            "data: {\"type\":\"response.function_call_arguments.done\",\"output_index\":0,\"arguments\":\"{\\\"ok\\\":true}\"}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_3\",\"model\":\"gpt-5.4\"}}\n\n"
        );
        let frames = parser.push(stream_bytes.as_bytes());
        let ev0 = mapper
            .map_frame(frames[0].clone(), None)
            .ok()
            .flatten()
            .unwrap();
        assert!(ev0.observation.is_none()); // empty service_tier must be ignored
        let _ = mapper.map_frame(frames[1].clone(), None).ok().unwrap();
        let ev2 = mapper
            .map_frame(frames[2].clone(), None)
            .ok()
            .flatten()
            .unwrap();
        assert!(matches!(
            &ev2.event.facts[0],
            CanonicalEvent::ToolCallDelta { arguments, .. } if arguments == "{\"ok\":true}"
        ));
    }

    #[test]
    fn maps_responses_sse_sequence_and_filters_internal_metadata() {
        let mut parser = SseFrameParser::default();
        let mut mapper = ResponsesEventMapper::new("gpt-5.4");
        let stream_bytes = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5.4\"}}\n\n",
            "event: response.metadata\n",
            "data: {\"type\":\"response.metadata\",\"internal\":true}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"Hello\"}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5.4\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5,\"total_tokens\":15,\"input_tokens_details\":{\"cached_tokens\":4}}}}\n\n"
        );
        let frames = parser.push(stream_bytes.as_bytes());
        assert_eq!(frames.len(), 4);
        let ev1 = mapper
            .map_frame(frames[0].clone(), None)
            .ok()
            .flatten()
            .unwrap();
        assert!(matches!(ev1.event.facts[0], CanonicalEvent::Started { .. }));
        // internal metadata frame must be filtered out
        assert!(
            mapper
                .map_frame(frames[1].clone(), None)
                .ok()
                .flatten()
                .is_none()
        );
        let ev3 = mapper
            .map_frame(frames[2].clone(), None)
            .ok()
            .flatten()
            .unwrap();
        assert_eq!(ev3.event.facts.len(), 2); // ContentAdded + TextDelta
        let ev4 = mapper
            .map_frame(frames[3].clone(), None)
            .ok()
            .flatten()
            .unwrap();
        assert_eq!(ev4.event.facts.len(), 2); // Usage + Completed
        assert!(mapper.is_completed());
    }

    #[test]
    fn maps_function_call_initial_name_and_ignores_web_search_content_kind() {
        let mut parser = SseFrameParser::default();
        let mut mapper = ResponsesEventMapper::new("gpt-5.4");
        let stream_bytes = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_2\",\"model\":\"gpt-5.4\"}}\n\n",
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"web_search_call\",\"id\":\"ws_1\"}}\n\n",
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"lookup\"}}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_2\",\"model\":\"gpt-5.4\"}}\n\n"
        );
        let frames = parser.push(stream_bytes.as_bytes());
        assert_eq!(frames.len(), 4);
        let _ = mapper.map_frame(frames[0].clone(), None).ok().unwrap();
        let ev_ws = mapper
            .map_frame(frames[1].clone(), None)
            .ok()
            .flatten()
            .unwrap();
        assert!(ev_ws.event.facts.is_empty());
        let ev_fn = mapper
            .map_frame(frames[2].clone(), None)
            .ok()
            .flatten()
            .unwrap();
        assert_eq!(ev_fn.event.facts.len(), 2); // ContentAdded(ToolCall) + initial ToolCallDelta(name)
        assert!(matches!(
            &ev_fn.event.facts[1],
            CanonicalEvent::ToolCallDelta { id, name, .. } if id == "call_1" && name.as_deref() == Some("lookup")
        ));
        let ev_done = mapper
            .map_frame(frames[3].clone(), None)
            .ok()
            .flatten()
            .unwrap();
        assert!(matches!(
            &ev_done.event.facts[0],
            CanonicalEvent::Completed {
                reason: FinishReason::ToolCall,
                ..
            }
        ));
    }
}
