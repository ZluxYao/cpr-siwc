# CPR SIWC 双授权（`personal.cpr-siwc`）

面向 `codex-proxy-rs`（CPR `3.70.0`）的独立双授权插件：保留 CPR 原生 **Codex OAuth (OA)** 账号用于 5h/7d 额度监控、套餐识别、到期同步与 `cpr-sentinel` 巡检，同时为指定账号独立挂载 **Sign in with ChatGPT (SIWC)** 凭据，经 CPR 官方 `upstream_adapter` v5 将 `/v1/responses` 推理流量转发至 `https://api.openai.com/v1/responses`。

## 核心特性

- **同账号双授权，零修改 OA 凭据**：SIWC 凭据独立使用 AES-256-GCM 加密存在插件私有状态槽，绝不覆盖 CPR 原生 Codex OAuth 令牌。
- **零特征头泄露 + 同出口代理**：授权换票、令牌刷新、资格验证与流式推理全部经 CPR `host.account_http` 发出，自动复用该号在 CPR 里绑定的出口代理，出站头严格白名单重建（零 `ChatGPT-Account-Id` / Cookie / Codex 头泄露）。
- **安全门禁与 403 熔断**：绑定后默认不开启，需点击「验证资格」确认非 403 才允许打开开关；运行期若收到 `subscription_sharing_user_not_eligible` 自动标红并关闭该号 SIWC 通道，保留 OA 凭据完好。
- **单飞防并发撞死刷新令牌**：按账号粒度加锁刷新，严格遵守 OpenAI `earliest_refresh_at` 与短租约半周期退避，并支持后台 `maintenance` 静默续期。
- **完整协议清洗与 GPE2 流式转码**：清洗 19 项 SIWC 不支持参数、`system → developer`、`configuration_update` 与 `reasoning_effort` 提升、`function/custom` 工具按 `namespace="functions"` 归组、过滤内部 metadata 帧并准确回传用量计费与首字观测。

## 安装与配置步骤

1. 在 GitHub Releases 下载最新 `personal.cpr-siwc-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz`，于 CPR 后台「插件管理」上传安装；
2. 创建插件实例时：
   - 在 **密钥配置（`encryptionKey`）** 填入至少 16 位固定随机口令（用于 AES-256-GCM 加密保存 SIWC 令牌）；
   - 在 **能力绑定** 中启用 `upstream_adapter`（阶段 `upstream`，失败策略 `reject`，Provider 选择 `openai`）；
3. 打开左侧「**SIWC 双授权**」管理页：
   - 对目标 OpenAI OAuth 账号点击「**绑定 SIWC**」→ 生成授权链接并在浏览器登录 ChatGPT → 复制 `http://127.0.0.1:1455/auth/callback?...` 粘贴提交；
   - 点击「**验证资格**」确认返回 `HTTP 200`（资格已通过）；
   - 打开该行的「**推理通道**」开关，插件将自动递增 `syncNonce` 触发 CPR 热同步 `upstream_adapter` 生效（未开启的账号继续原生走 Codex OAuth，0 额外开销）。
