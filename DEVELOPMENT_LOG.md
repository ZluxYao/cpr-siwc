# CPR SIWC 双授权（`cpr-siwc`）开发日志

## 2026-12-31 (Asia/Shanghai) — `v0.1.9`：放开 CPR 宿主版本上限至 `>=3.70.0-rc.4`，支持 CPR 升级后自动启动

- **问题**：CPR 升级至 `3.71.0` 时，原清单声明 `>=3.70.0-rc.4, <=3.70.0` 导致重启后保持未启动。
- **改动**：
  - [plugin.json](file:///Users/zlux/subPlugin/cpr-siwc/plugin.json)：`engines.codex-proxy-rs` 改为 `>=3.70.0-rc.4`，版本递增至 `0.1.9`（同步更新 [Cargo.toml](file:///Users/zlux/subPlugin/cpr-siwc/backend/Cargo.toml)、[Cargo.lock](file:///Users/zlux/subPlugin/cpr-siwc/backend/Cargo.lock)、[package.json](file:///Users/zlux/subPlugin/cpr-siwc/frontend/package.json)）；
  - [host_compatibility.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/tests/host_compatibility.rs)：新增 `!requirement.comparators.is_empty()` 校验并覆盖 `3.70.1 / 3.71.0 / 3.99.0 / 4.0.0`；
  - 新增 [v0.1.9.md](file:///Users/zlux/subPlugin/cpr-siwc/docs/releases/v0.1.9.md)，更新 [TASKS.md](file:///Users/zlux/subPlugin/cpr-siwc/TASKS.md)。
- **验证**：`cargo fmt --check`、`cargo test --locked --offline`（14 项单测 + 1 项宿主兼容测试，15/15 通过）。
- **未验证项**：待 GitHub Actions 发包后在真实 CPR `3.71.0` 宿主机升级并验证重启自动启动。

## 2026-12-31 (Asia/Shanghai) — `v0.1.8`：修复复制链接时弹窗闪烁与授权热重载竞态抖动

- **问题**：用户反馈在 CPR 沙箱 iframe 中点击「复制链接」时界面会一闪一闪，且完成 SIWC 授权后页面偶发错乱。
- **根因**：
  1. `clipboard.ts` 在 `document.body` 挂载 `top: -9999px` 的 `<textarea>` 并调用无 `preventScroll` 的 `focus()`，触发 `ZDialog` 焦点陷阱争抢与 CPR 自动伸展 iframe 滚动回弹；
  2. 授权自动开启通道触发 `syncNonce++` 热重载期间立即调用 `api.bootstrap()` 可能竞态失败。
- **改动**：
  - [clipboard.ts](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/clipboard.ts)：回退 `textarea` 改挂于 `[aria-modal="true"]` 内当前视口位置，使用 `focus({ preventScroll: true })` 并在复制后平滑归还焦点；
  - [App.vue](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/App.vue)：`completeAuth`/`toggleAccount` 成功后先本地即时更新槽位与汇总，再经 `reloadBootstrapSettled` 延迟并静默重试刷新；
  - 版本与发布说明：升级至 `0.1.8`，新增 [v0.1.8.md](file:///Users/zlux/subPlugin/cpr-siwc/docs/releases/v0.1.8.md)。
- **验证**：`npm run build`、`cargo test --offline`（15/15）、`cargo clippy -D warnings`（0 警告）、`cargo fmt --check` 通过。
- **未验证项**：待推送并在真实 CPR 宿主机升级后验证弹窗复制与授权热切稳定性。

## 2026-12-31 (Asia/Shanghai) — `v0.1.7`：修复 CPR 沙箱 iframe 内「复制链接」失败

- **问题**：CPR 沙箱 iframe 禁止 `navigator.clipboard.writeText`，导致绑定弹窗点击「复制链接」报错。
- **具体改动与涉及文件**：
  - [clipboard.ts](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/clipboard.ts)（新增）与 [App.vue](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/App.vue)：`navigator.clipboard.writeText` 失败时自动降级为离屏 `textarea` + `document.execCommand('copy')`，同时支持点击 `.url-box` 一键全选授权链接；
  - 版本与发布说明：`plugin.json`、`frontend/package.json`、`backend/Cargo.toml` 升级至 `0.1.7`，新增 [v0.1.7.md](file:///Users/zlux/subPlugin/cpr-siwc/docs/releases/v0.1.7.md)。
- **验证**：
  - 前端：`npm run build`（`vue-tsc --noEmit && vite build`，358ms）通过；
  - 后端：`cargo test --offline`（15/15 通过）、`cargo clippy --locked --offline --all-targets -- -D warnings`（0 警告）、`cargo fmt --check` 通过。
- **未验证项**：待推送并在真实 CPR `3.70.0` 宿主升级 `v0.1.7` 后验证沙箱 iframe 一键复制链接。

## 2026-12-30 (Asia/Shanghai) — `v0.1.6`：移除 `encryptionKey` 橙色提醒条、全面对齐哨兵 UI 风格与一键自动验证开启

- **需求**：用户反馈 `encryptionKey` 橙色提醒条没必要且容易引起困惑；同时希望 `cpr-siwc` 独立页面借鉴 `cpr-sentinel` 的视觉与信息层级，能一眼分辨「正常 / 降智」、看到彩色套餐档位、配额进度条、分组/订阅筛选，并与哨兵保持一致的账号排序。
- **具体改动与涉及文件**：
  - [host.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/host.rs)：`CprOpenAiAccount` 扩展提取 `proxyCountry`、`weight`、`quota5hUsed/ResetAt/LimitPercent`、`quota7dUsed/ResetAt/LimitPercent`、`quotaLimitReached`（完整复用 `cpr-sentinel` 的 `windowSeconds` / `accountWide` / `quotaSettings` 解析规则）；
  - [main.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/main.rs)：`POST api/siwc/complete` 新增可选 `autoVerify` 与 `autoEnable`（支持保存凭据后自动验证资格、通过则自动开启 SIWC 通道并热同步适配器，遇 403 自动保留原生 OA）；
  - [plans.ts](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/plans.ts)、[types.ts](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/types.ts)、[api.ts](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/api.ts)：引入与 `cpr-sentinel` 一致的订阅档位归一/配色/排序工具与新字段类型；
  - [App.vue](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/App.vue) & [style.css](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/style.css)：
    - 移除顶部橙色 `encryptionKey` 警告条（`plugin.json` 仍保留其为可选字段，说明更新为默认基于实例 ID 自动派生密钥）；
    - 新增工具栏「全部分组」「全部订阅」「排序方式（默认名称自然排序同哨兵 / 按订阅档位 / SIWC 状态优先）」下拉框；
    - 表格升级为头像 + 邮箱/账户名、彩色档位徽章（`Pro 500` / `Pro 200` / `Pro 100` / `Team 5x` / `Plus` / `Team 1x` 等）+ 5h/7d 配额条（含 `限N%` 刻度线与倒计时）、语义着色分组徽章（`正常` 绿 / `降智` 红、多分组折叠 `+N`）+ CPR 状态胶囊 + 代理国旗；
    - 绑定/重授权第 2 步默认勾选「保存后自动验证资格，验证通过后自动开启 SIWC 推理通道」；
  - 版本与发布说明：`plugin.json`、`frontend/package.json`、`backend/Cargo.toml` 升级至 `0.1.6`，新增 [v0.1.6.md](file:///Users/zlux/subPlugin/cpr-siwc/docs/releases/v0.1.6.md)。
- **验证**：
  - 前端：`npm run build`（`vue-tsc --noEmit && vite build`，334ms）通过；
  - 后端：`cargo test --offline`（14 项单测 + 1 项 `host_compatibility`，15/15 通过）、`cargo clippy --locked --offline --all-targets -- -D warnings`（0 警告）、`cargo fmt --check` 通过。
- **未验证项**：待用户在 CPR `3.70.0` 升级至 `v0.1.6` 后实测页面视觉呈现、筛选排序与一键绑定→自动验证→自动开启全流程。

## 2026-12-30 (Asia/Shanghai) — `v0.1.5`：修复 CPR 扩展页沙箱 iframe 中 `Failed to fetch`

- **问题**：用户在真实 CPR `3.70.0` 成功启用并打开 `cpr-siwc` `v0.1.4` 页面后，接口调用报 `Failed to fetch`。
- **根因**：CPR `3.70.0` 管理扩展 v2 页面运行在沙箱 iframe 中，必须通过宿主注入的 `window.codexProxyPlugin.request({ method, path, query, contentType, body })` 发起 RPC 代理调用，而非浏览器原生 `fetch('./api/...')`。
- **具体改动与涉及文件**：
  - [types.ts](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/types.ts)：补齐 `PluginBridge` 类型声明（`version: number`, `theme: string`, `request(...)`）；
  - [api.ts](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/api.ts)：改用 `window.codexProxyPlugin.request` 调用管理路由并解码 `ArrayBuffer` JSON 响应；
  - 版本与发布说明：`plugin.json`、`frontend/package.json`、`backend/Cargo.toml`、`backend/Cargo.lock` 升级至 `0.1.5`，新增 `docs/releases/v0.1.5.md`。
- **验证**：
  - 前端：`npm run build`（`vue-tsc --noEmit && vite build`，336ms）通过；
  - 后端：`cargo test --offline`（15/15 通过）、`cargo clippy --locked --offline --all-targets -- -D warnings`（0 警告）、`cargo fmt --check` 通过。
- **未验证项**：待用户在 CPR `3.70.0` 升级至 `v0.1.5` 后验证账号列表正常加载与绑定/验证/推理全链路。

## 2026-12-30 (Asia/Shanghai) — `v0.1.4`：修复真实 CPR `3.70.0` 启用插件时「上游适配器注册失败」阻塞问题

- **问题**：用户在真实 CPR `3.70.0` 启用 `cpr-siwc` `v0.1.2` 时报错「上游适配器注册失败」。
- **根因定位**：核查 CPR `gateway-plugin/runtime/src/{generation/instance.rs,generation/state.rs,callback/private_state.rs}`：候选实例启动后在 `Stage::Registration` 阶段调用 `upstream_adapter.register`，此时宿主尚未提交状态 fence 并调用 `PluginPrivateState::activate(owner)`，因此注册回调中调用 `host.state.get` 会被宿主直接返回 `PermissionDenied`，导致 `read_registration` 失败并报「上游适配器注册失败」。
- **具体改动与涉及文件**：
  - [plugin.json](file:///Users/zlux/subPlugin/cpr-siwc/plugin.json)：在 `configurationSchema` 新增由插件自动维护的 `enabledAccountIds`（字符串数组，默认 `[]`）；
  - [main.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/main.rs)：启动握手直接解析 `Handshake.configuration.enabledAccountIds` 存入 `Runtime.configured_enabled_ids`，`UPSTREAM_ADAPTER_REGISTER` 改为纯无状态 `build_adapter_registration`（零 `host.state.*` RPC）；后台 `maintenance` 对比 `list_enabled_account_ids` 与 `configured_enabled_ids` 检测漂移并安全同步；新增无状态注册单元测试；
  - [host.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/host.rs)：`trigger_adapter_resync` 接收最新 `enabled_account_ids`，写入 `configuration.enabledAccountIds` 并递增 `syncNonce`；
  - 版本与发布说明：`plugin.json`、`frontend/package.json`、`backend/Cargo.toml`、`backend/Cargo.lock` 升级至 `0.1.4`，新增 `docs/releases/v0.1.4.md`。
- **验证**：
  - 前端：`npm run build`（`vue-tsc --noEmit && vite build`，310ms）通过；
  - 后端：`cargo test --offline`（14 项单测 + 1 项 `host_compatibility`，15/15 通过）、`cargo clippy --locked --offline --all-targets -- -D warnings`（0 警告）、`cargo fmt --check` 通过。
- **未验证项 / 限制**：
  - 待用户在真实 CPR `3.70.0` 安装 `v0.1.4` 复测启用、绑定 SIWC、验证资格、开启通道与流式推理。

## 2026-12-30 (Asia/Shanghai) — `v0.1.3`：第三轮 CPR `observation`/`failure`/`event` 边界校验与推理热路径解耦

- **问题 / 复核目标**：按用户要求继续排查剩余隐患，逐行核对 CPR `upstream_adapter/{observation,failure,event}.rs` 与 `management/validation.rs` 边界校验逻辑及前端提示条样式。
- **具体改动与涉及文件**：
  - [gateway.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/gateway.rs)：
    - 新增 `sanitize_failure`（约束 `status ∈ [400, 599]`、`code`/`error_type` 去控制字符且 ≤256 字节、`retry_after_ms ≤ 24h`）、`sanitize_http_version`（非法版本回退 `"unknown"`）与 `sanitize_bounded`（净化 `service_tier` ≤64 字节且过滤空串、`Started.id`/`ToolCallDelta.id`/`model`/`name` 去控制字符与限长），杜绝任何畸形上游响应触发 CPR `invalid(sent)` 协议报错；
    - 补全 `response.function_call_arguments.done` / `response.custom_tool_call_input.done` 兜底，避免上游跳过 `.delta` 而在 `.done` 一次性交付参数时丢失工具参数；
    - `mark_account_ineligible` 移出推理热路径的实例重载调用，仅 1ms 写槽位标红与停用，避免阻塞故障切号或在 `send_failure` 前触发旧进程 `quiesce()`。
  - [main.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/main.rs)：
    - `Runtime` 缓存最近一次 `handle_register_adapter` 注册的 `registered_account_ids` 快照，由后台 `handle_maintenance` 周期做漂移检测并安全触发 `trigger_adapter_resync`。
  - [style.css](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/style.css) & [App.vue](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/App.vue)：
    - 优化 `.notice` 提示条内部文本 `flex: 1` 与右侧操作按钮 `.notice-action` 防挤压对齐。
  - 版本与发布说明：`plugin.json`、`frontend/package.json`、`backend/Cargo.toml`、`backend/Cargo.lock` 升级至 `0.1.3`，新增 `docs/releases/v0.1.3.md`。
- **验证**：
  - 前端：`npm run build`（`vue-tsc --noEmit && vite build`，343ms）通过；
  - 后端：`cargo test --offline`（13 项单测 + 1 项 `host_compatibility`，14/14 通过）、`cargo clippy --locked --offline --all-targets -- -D warnings`（0 警告）、`cargo fmt --check` 通过。
- **未验证项 / 限制**：
  - 仍需在真实 CPR `3.70.0` 宿主机安装 `v0.1.3` 包做端到端真实账号实测。

## 2026-12-30 (Asia/Shanghai) — `v0.1.2`：第二轮协议与安全深度复核（防毁一次性 RT / 音频输入修复 / Prompt Cache 隔离 / OIDC 与会话清理）

- **问题 / 复核目标**：按用户要求继续深度排查，逐行对照 CPR 历史原生 SIWC 实现（`f287348ed~1`）、`sub2api-ranxi2001`、`sub2api-zuchengchen` 与 `CLIProxyAPI` 的请求/认证细节。
- **具体改动与涉及文件**：
  - [siwc.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/siwc.rs)：
    - 在 `complete_authorization` 与 `ensure_fresh_access_token` 调用 `POST /api/accounts/oauth/token` **之前**预热 OpenAI JWKS，避免 JWKS 临时失败白白消耗一次性授权码或轮换作废旧 `refresh_token`；
    - 新增结构化 `is_siwc_eligibility_rejection` / `is_siwc_eligibility_error_obj`（仅匹配 `error.code`/`type`、`upstream_error.code`/`type` 与 403 精确旧文案 `"User is not eligible for subscription sharing."`），杜绝普通 400 回显误判；
    - `valid_issued_client_id` 上限放宽至 200（对齐 CPR 原版 `grant.rs`），`complete_authorization` 同步应用短租约半周期退避。
  - [gateway.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/gateway.rs)：
    - 移除仅适用于 `chatgpt.com/backend-api/codex` 的 `input_audio → input_audio_url` 误改写，保留官方 `api.openai.com/v1/responses` 原生 `input_audio`；
    - 增补清理 `generate`、`stream_options` 字段并移除不支持的 `tool_search`；
    - 新增 `derive_isolated_uuid`，对入站 `session_id` 头与请求体 `prompt_cache_key` 按 `(client_key_id, account_id, raw)` 派生隔离 UUID，兼顾缓存命中与跨租户隔离。
  - [crypto.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/crypto.rs)：
    - 补全 JWT `crit` 扩展拦截、JWKS `alg`/`use`/`key_ops` 与重复 `kid` 校验、OIDC `azp` 多受众校验、`nbf`/`iat` 时钟检查与 `sub` 控制字符过滤。
  - [store.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/store.rs) & [main.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/main.rs)：
    - 维护 `auth_sessions` 索引，新建会话和后台 `maintenance` 周期自动清理过期会话（单账号上限 3 条），避免撑爆 256 条命名空间配额。
  - 版本与发布说明：`plugin.json`、`frontend/package.json`、`backend/Cargo.toml`、`backend/Cargo.lock` 升级至 `0.1.2`，新增 `docs/releases/v0.1.2.md`。
- **验证**：
  - 前端：`npm run build`（`vue-tsc --noEmit && vite build`，375ms）通过；
  - 后端：`cargo test --offline`（12 项单测 + 1 项 `host_compatibility`，13/13 通过）、`cargo clippy --locked --offline --all-targets -- -D warnings`（0 警告）、`cargo fmt --check` 通过。
- **未验证项 / 限制**：
  - 仍需在真实 CPR `3.70.0` 宿主机安装 `v0.1.2` 包做端到端真实 OpenAI SIWC 账号实测。

## 2026-12-30 (Asia/Shanghai) — `v0.1.1`：逐项对照 CPR `3.70.0` 宿主合同复核并修复 8 项关键缺陷

- **问题 / 复核目标**：按用户要求对 `v0.1.0` 代码逐行对照 `codex-proxy-rs` 3.70.0 源码（`gateway-api`、`gateway-plugin/runtime`、`gateway-core`、`providers/openai`）排查潜在运行期缺陷。
- **具体改动与涉及文件**：
  - [host.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/host.rs)：
    - 修复分页总数读取（对齐 `data.page.totalPages` / `data.page.total`，解决超过 100 账号截断）；
    - 修复出口代理名读取（对齐 `outboundProxySummary.name` / `outboundProxyEndpoint`，解决配了代理仍显示「直连出口」）；
    - 新增 `has_upstream_binding` 检测，并在 `trigger_adapter_resync` 中自动补全缺失的 `personal.cpr-siwc.upstream-adapter`（`stage: "upstream"`, `failurePolicy: "reject"`, `providerIds: ["openai"]`）绑定，避免装完插件却无流量命中 SIWC。
  - [gateway.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/gateway.rs)：
    - `normalize_siwc_request_body` 强制覆写 `payload["model"] = request.upstream_model`，支持 CPR 模型别名映射路由；
    - 推理前校验槽位 `enabled && eligibility != Ineligible`，防 403 窗口期无效请求；
    - HTTP 401 先自动单飞强刷 SIWC Token 重试一次；仍失败时记录 SIWC 侧错误并返回 `Unavailable`（不返回 `Unauthorized`，避免 CPR `SelectedConnection::record_failure` 误将底层健康的 Codex OAuth 账号标死成 `CredentialExpired`）；
    - 命中 `subscription_sharing_user_not_eligible` 标红并自动触发适配器同步；
    - `ResponsesEventMapper` 改用 `BTreeMap<u32, ContentKind>` 校验内容类型一致性，忽略 `web_search_call` 等非文本项，为 `function_call`/`custom_tool_call` 首帧发出名称声明，支持 `response.refusal.delta`。
  - [siwc.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/siwc.rs) & [main.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/main.rs)：
    - 绑定兑换、资格验证、手动刷新前检查 `runtime.enabled`，对 CPR 停用账号给出明确中文提示；
    - `verify_eligibility` 改为增量解析 SSE 流（上限 64KB，准确识别 200 流内 `response.failed`/`error` 与 403，且支持 401 自动强刷重试一次）；
    - `api/bootstrap` 返回 `hasUpstreamBinding`；`api/adapter/sync` 改为先读启用列表再触发重载，消除旧进程 `quiesce()` 竞态。
  - [store.rs](file:///Users/zlux/subPlugin/cpr-siwc/backend/src/store.rs)、[types.ts](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/types.ts)、[App.vue](file:///Users/zlux/subPlugin/cpr-siwc/frontend/src/App.vue)：
    - 修复「资格验证通过」KPI 卡片误绑定到 `bound` 筛选的缺陷，新增 `verified` 筛选项；
    - 新增缺失 `upstream` 绑定提示条与一键「补全绑定并同步」按钮；
    - 移除未生效的 `bypassCodexVscodeUa` 死配置字段。
  - 版本与发布说明：`plugin.json`、`frontend/package.json`、`backend/Cargo.toml`、`backend/Cargo.lock` 升级至 `0.1.1`，新增 `docs/releases/v0.1.1.md`。
- **验证**：
  - 前端：`npm run build`（`vue-tsc --noEmit && vite build`，358ms，`dist/app.js` 148.24 kB / `dist/app.css` 96.45 kB）通过；
  - 后端：`cargo test --offline`（10 项单测 + 1 项 `host_compatibility`，11/11 通过）、`cargo clippy --locked --offline --all-targets -- -D warnings`（0 警告）、`cargo fmt --check` 通过。
- **未验证项 / 限制**：
  - 仍需在真实 CPR `3.70.0` 宿主机安装 `v0.1.1` 包做真实 OpenAI SIWC 账号端到端绑定、验证、热切换与流式推理实测。

## 2026-12-30 (Asia/Shanghai) — `v0.1.0`：初始化独立双授权 SIWC 插件（上游适配器 v5 + 加密槽位 + 管理界面）

- **需求**：在不对 `codex-proxy-rs` 本体和 `cpr-sentinel` 做入侵改动的前提下，新建独立插件 `cpr-siwc`，为 CPR 现有 OpenAI OAuth 账号提供「OA 保留查额度/套餐 + SIWC 独立加密托管转发 `/v1/responses`」双授权能力。
- **架构与设计要点**：
  - 综合 CPR 历史原生 SIWC（`f287348ed~1`）、`sub2api-ranxi2001`、`sub2api-zuchengchen`、`sub2api-z` 与 `CLIProxyAPI` 最佳实践；
  - 出站采用 CPR SDK 的 `HostClient::account_http`（流式读取 + 自动沿用账号在 CPR 中绑定的出口代理 + 零 `ChatGPT-Account-Id` / Cookie / Codex 特征头泄露）；
  - 凭据使用 `ring` AES-256-GCM 加密（AAD 绑定 `accountId`）存入插件 `siwc` 命名空间，配合按账号 `RefreshLocks` 单飞锁与 CAS 版本号防止并发刷新撞死一次性 `refresh_token`；
  - 账号开启/关闭 SIWC 通道后，插件调用 `POST /api/admin/plugins/instances/update`（省略 `secrets` 保留密钥、递增 `syncNonce`）自动触发 CPR 重新执行 `upstream_adapter.register`，热更新接管 `account_ids` 列表。
- **主要交付文件**：
  - 清单与构建：`plugin.json`、`rust-toolchain.toml`、`backend/Cargo.toml`、`backend/tests/host_compatibility.rs`、`scripts/{install_packager.py,package.sh,verify_artifact.py}`、`.github/workflows/build.yml`；
  - 后端：`backend/src/{crypto.rs,host.rs,store.rs,siwc.rs,gateway.rs,main.rs}`；
  - 前端：`frontend/{package.json,vite.config.ts,tsconfig.json,index.html}`、`frontend/src/{main.ts,types.ts,api.ts,style.css,App.vue,visible-area.ts,components/ViewportDialog.vue}`；
  - 文档：`PROJECT.md`、`TASKS.md`、`README.md`、`docs/releases/v0.1.0.md`。
- **验证**：
  - 前端：`pnpm install --offline --frozen-lockfile` + `npm run build`（`vue-tsc --noEmit && vite build`，456ms，输出 `dist/app.js` 147.5 kB / `dist/app.css` 96.45 kB）通过；
  - 后端：`cargo test --offline`（9 项单元测试 + 1 项 `host_compatibility` 清单合同测试，10/10 通过）、`cargo clippy --locked --offline --all-targets -- -D warnings`（0 警告）、`cargo fmt --check` 通过；
  - 清单一致性：`plugin.json`、`frontend/package.json`、`backend/Cargo.toml` 版本统一为 `0.1.0`，`docs/releases/v0.1.0.md` 齐备。
- **未验证项 / 限制**：
  - 尚未在真实 CPR `3.70.0` 宿主机加载 `.tar.gz` 包完成真实 OpenAI SIWC 账号端到端登录、资格验证与流式推理实测；
  - `v0.1.0` 先提供 HTTP SSE `/v1/responses` 转发，WebSocket 同连接续链留作后续迭代。
