# CPR SIWC 双授权（`cpr-siwc`）开发日志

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
