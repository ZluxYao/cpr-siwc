# CPR SIWC 双授权（`cpr-siwc`）任务清单

## 已完成

- [x] `v0.1.0`：初始化独立插件仓库 `cpr-siwc`（`personal.cpr-siwc`），对齐 CPR `3.70.0` `upstream_adapter` v5 / `management` v2 / `maintenance` 合同
- [x] 实现 `crypto.rs`：AES-256-GCM（AAD 绑定账号 ID）凭据加密、PKCE S256、OpenAI JWKS RS256 `id_token` 验签（兼容 `aud` 字符串与数组）
- [x] 实现 `siwc.rs` + `store.rs`：SIWC 动态注册授权、重授权复用 `client_id` + `id_token_hint` + `login_hint`、严格回调校验、按账号单飞刷新锁（遵守 `earliest_refresh_at` 与短租约半周期退避）与轻量资格验证（默认绑定后待验证不自动开启）
- [x] 实现 `gateway.rs`：19 项不支持字段清洗、`configuration_update` 与 `reasoning_effort` 提升、`function/custom` 工具按 `namespace="functions"` 归组、内联 `input_audio` 规范化、纯白名单出站头（经 `host.account_http` 复用账号出口代理且零 `ChatGPT-Account-Id` 泄露）、完整 Responses SSE → CPR `UpstreamAdapterEvent` (GPE2) 增量转码与 `subscription_sharing_user_not_eligible` 403 自动降级标红
- [x] 实现 `host.rs` + `main.rs`：OpenAI OAuth 账号列表拉取、切换开关自动递增 `syncNonce` 触发 CPR `upstream_adapter.register` 热重载、后台 `maintenance` 定期刷新到期令牌
- [x] 构建 Vue 3 + `@codex-proxy/ui` 管理界面（浅/深色联动、KPI 概览与状态筛选、双授权一键通道开关、绑定/重授权向导弹窗、资格验证、手动刷新、解绑确认与插件设置）
- [x] 配置打包脚本（`scripts/package.sh`、`scripts/verify_artifact.py`）与 GitHub Actions `x86_64-unknown-linux-gnu` 自动发布流水线

- [x] `v0.1.1`：对照 CPR `3.70.0` 宿主源码深度复核并修复 8 项隐患（分页与代理名对齐、缺失 `upstream` 绑定自动检测与一键补全、`upstream_model` 覆写、SIWC 401 强刷重试与 OA 故障隔离、SSE `ContentKind` 强校验、`verify_eligibility` 流内错误识别、停用账号提示、前端 verified 筛选与死字段清理）
- [x] `v0.1.2`：第二轮安全与协议深度复核（JWKS 预热防毁一次性 RT、移除 `input_audio` 误改写、清理 `generate`/`stream_options`/`tool_search`、跨租户 `session_id`/`prompt_cache_key` 隔离、OIDC `crit`/`azp`/`nbf`/`iat` 校验、结构化 403 识别防误判、`auth_sessions` 过期自动清理）
- [x] `v0.1.3`：第三轮 CPR `observation`/`failure`/`event` 边界全面净化、推理热路径解耦至后台 `maintenance` 漂移重同步、`.done` 工具参数兜底及提示条按钮排版优化
- [x] `v0.1.4`：修复 CPR 首次启用时「上游适配器注册失败」（`Stage::Registration` 状态 fence 未激活导致 `host.state.get` 返回 `PermissionDenied`，改为无状态读取 `configuration.enabledAccountIds`）
- [x] `v0.1.5`：修复 CPR 沙箱 iframe 内 `Failed to fetch`（前端改用官方 `window.codexProxyPlugin.request` v2 Bridge）
- [x] `v0.1.6`：移除冗余 `encryptionKey` 橙色提醒条；全面升级 UI 对齐 `cpr-sentinel`（正常绿/降智红分组着色、彩色套餐档位徽章、5h/7d 配额条与上限刻度/倒计时、代理国旗、分组/订阅/同哨兵名称排序筛选）；授权弹窗支持默认勾选「保存后自动验证并开启 SIWC 通道」
- [x] `v0.1.7`：修复 CPR 沙箱 iframe 内「复制链接」失败（新增 `execCommand('copy')` 自动降级回退与链接框一键全选）
- [x] `v0.1.8`：修复弹窗复制链接时焦点陷阱/滚动闪烁，授权及通道热切换改为先局部即时更新再平滑等待热重载刷新
- [x] `v0.1.9`：移除 `plugin.json` 中 `engines.codex-proxy-rs` 的 `<=3.70.0` 上限并改为 `>=3.70.0-rc.4`（同步更新 `host_compatibility.rs`），支持 CPR `3.71.0` 及后续正式版升级重启后自动启动

## 待办 / 后续演进

- [ ] 在真实 CPR `3.71.0+` 宿主机升级 `v0.1.9` 包，实测重启自动启动及无闪烁复制 / SIWC 绑定转发闭环
- [ ] Phase 2：评估并按需补充 SIWC WebSocket 续链（`previous_response_id` 同连接复用）与 `codex_vscode` UA 自动旁路回落原生 Codex OAuth
