# CPR SIWC 双授权（`personal.cpr-siwc`）项目说明

## 产品定位

`cpr-siwc` 是面向 `codex-proxy-rs`（CPR `3.70.0`）的独立双授权上游适配器插件（与原版 `codex-proxy-rs` 本体及 `cpr-sentinel` 完全解耦）。

- **双授权挂载模型**：
  - CPR 内置 OpenAI 账号表继续保存并维护普通 **Codex OAuth (OA)** 凭据，原样保留 5h/7d 额度进度、套餐识别、订阅到期同步、权重调度、分组、并发/RPM 限流、`cpr-sentinel` 监控与生命周期沉淀；
  - 插件在私有加密状态槽（`siwc` 命名空间，AES-256-GCM，AAD 绑定 `accountId`）独立保存每个账号的 **Sign in with ChatGPT (SIWC)** 凭据与通道开关；
  - 当账号通过资格验证且开启 SIWC 开关后，插件通过 `upstream_adapter` v5 仅接管已启用的 `account_ids`，经 `host.account_http`（自动复用该号在 CPR 里绑定的出口代理且零 `ChatGPT-Account-Id` 泄露）流式转发至 `https://api.openai.com/v1/responses`；关闭开关即一键切回原生 Codex OAuth。

## 目录结构

- `plugin.json`：CPR v2 插件清单（声明 `upstream_adapter` v5、`management` v2、`maintenance`、`secretFields: ["encryptionKey"]` 及 `siwc / auth_sessions / config` 状态命名空间）
- `backend/`：Rust 2024 后端二进制 `cpr-siwc`
  - `src/crypto.rs`：AES-256-GCM 凭据加密、PKCE S256、OpenAI JWKS RS256 `id_token` 验签
  - `src/host.rs`：CPR 宿主状态 API、OpenAI OAuth 账号读取、插件实例 `syncNonce` 热重载同步
  - `src/store.rs`：单号加密槽位、账号索引、临时 OAuth 会话（消费即删）与按账号 `RefreshLocks` 刷新单飞锁
  - `src/siwc.rs`：SIWC 动态注册授权 URL、重授权复用 `client_id` + `id_token_hint`、回调强校验、令牌兑换/刷新（`earliest_refresh_at` + 短租约退避）与轻量资格验证
  - `src/gateway.rs`：Responses 请求体 19 项清洗、`system→developer`、`configuration_update` / `reasoning_effort` 提升、`function/custom` 工具按 `namespace="functions"` 归组、纯白名单出站头、增量 SSE → CPR `UpstreamAdapterEvent` (GPE2) 转码与 403 `subscription_sharing_user_not_eligible` 自动标红熔断
  - `src/main.rs`：插件主进程入口（注册 `UPSTREAM_ADAPTER_REGISTER`、`UPSTREAM_ADAPTER_EXECUTE`、`MANAGEMENT`、`RECONCILE`）
- `frontend/`：Vue 3 + TypeScript + `@codex-proxy/ui` 独立管理页（支持 CPR 深浅色联动）
- `scripts/`：打包与产物校验脚本（`install_packager.py`、`package.sh`、`verify_artifact.py`）
- `.github/workflows/build.yml`：GitHub Actions `linux/amd64` 自动打包与 Tag Release 发布

## 关键安全与运维约定

1. 强烈建议在 CPR 插件实例配置中填写固定 `encryptionKey`（`secretFields` 加密存储）；
2. 严禁把明文 Token、私钥、回调 URL 或真实用户邮箱写入文档或日志；
3. 版本变更只递增补丁版本（`0.1.x`），发版前须同步更新 `plugin.json`、`backend/Cargo.toml`、`backend/Cargo.lock`、`frontend/package.json`、`docs/releases/v*.md`、`DEVELOPMENT_LOG.md` 与 `TASKS.md`。
