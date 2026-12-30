# CPR SIWC 双授权（`cpr-siwc`）开发日志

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
