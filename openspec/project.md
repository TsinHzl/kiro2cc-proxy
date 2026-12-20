# 项目上下文

## 技术栈
- 语言：Rust 2024 edition
- HTTP 框架：axum 0.8 + tokio 1.x（full）+ hyper 1；`src/http_server.rs` 管理连接与停机
- HTTP 客户端：reqwest 0.12（stream、json、socks、rustls-tls）
- 序列化：serde / serde_json 1.0
- 日志：tracing + tracing-subscriber 0.3（env-filter，运行时可热重载）
- 同步：parking_lot 0.12、tokio::sync::Semaphore
- 安全：subtle 2.6（常量时间比较）、sha2、uuid 1.10
- 帧协议：AWS Event Stream，CRC32（ISO-HDLC），使用 crc32fast 1 和 bytes 1
- Token 计数：tiktoken-rs 0.12（cl100k_base BPE）
- 静态资源：rust-embed 8 + mime_guess 2
- CLI：clap 4.5
- 前端：React 18.3、TypeScript 5.6、Vite 5.4、Tailwind 3.4、TanStack Query 5；管理端用 i18next 管理中英文
- 构建：Cargo，release profile 启用 lto=thin + strip

## 架构约定

`src/main.rs` 创建共享状态。`adminPsw` 非空时才加载 `ApiKeyManager` 和 `UsageTracker`，并挂载 `/api/admin`、`/admin`、`/api/user`、`/user`。客户端持管理端创建的 API Key，使用 `x-api-key` 或 `Authorization: Bearer`；未启用管理功能时探活可用，但受保护的推理路由返回 401。

四个推理入口先检查 `src/codex/mod.rs::route`。`codexEnabled` 默认关闭；开启、原始模型名命中 Codex 模型表且存在未禁用账号时，直接进入 Codex 账号池。调度再按 `bound_codex_ids` 限制账号；仅绑定 Codex 的 Key 不能回退到 Kiro。开启隐私脱敏时，当前 Codex 直连路径返回 503，不转发原文。

### Kiro 路径（不含 Codex 直连）

```
Client (Anthropic format)
  │
  ▼
src/anthropic/middleware.rs   ← API Key / 子 Key 认证（额度检查）、RPM 计数、用量追踪
  │
src/anthropic/handlers/       ← /v1/messages 直通流式；/cc/v1/messages 额外 300s deadline
  │
src/anthropic/converter/      ← Anthropic → Kiro 协议转换（模型映射、JSON Schema 规范化）
  │
src/kiro/provider/            ← HTTP 发送 + 多账号故障转移（单凭据 3 次重试，单请求 9 次上限）
  │
src/kiro/token_manager/       ← MultiTokenManager：OAuth token 刷新、priority/balanced 负载均衡
  │
  ▼  (AWS Event Stream 二进制帧协议)
src/kiro/parser/              ← 二进制帧解码（CRC32 ISO-HDLC 校验）
  │
src/anthropic/stream/         ← Kiro 事件 → Anthropic SSE 状态机
  ▼
Client (Anthropic SSE format)
```

未直连的 `/v1/chat/completions`、`/v1/responses` 由 `src/openai/handlers.rs` 翻译为 Messages，调用 `post_messages_inner` 并传入 `ApiProtocol::OpenAi`，不再次分流。响应还原客户端模型名，结构化输出不追加 credits 汇总。Admin 连接探针和推理路由共用 `Arc<KiroProvider>`，并发限制和端点限流状态不能分开维护。

### 缓存、用量与状态

- 保持 `history[0]` 和会话派生稳定。`select_final_usage` 依次采用上游计量、前缀估算、账号指纹、比例兜底。开启 `promptCacheAccounting` 后，按 API Key 和映射后的 Kiro 模型模拟断点，成功后提交；不要将模拟命中率当作真实成本。
- Codex 成功请求按最终账号记账，`CodexIdentity` 同时包含编号和创建时间。`calculate_codex_cost` 复用 `codex_model_pricing`，普通输入扣除缓存读取；本地统计按北京时间，官方统计按 UTC。官方「今日」从 7 天历史中过滤当天，周期估算仍用完整窗口。
- `--config` 的父目录保存 API Key、用量、Codex 账号、会话和缓存快照；`--credentials` 的父目录保存 Kiro 统计、编号、余额缓存和模型登记记录。本地脚本默认使用 `app/config/`，Compose 挂载 `./data:/app/config`。
- 停机时先停止接收连接，最多等待 15 秒排空，再由 `main.rs` 等待维护任务并刷新状态。编号分配需保留启动时对历史用量和既有绑定的校准，防止删除后复用。

## 目录结构

```
src/
├── anthropic/              # Anthropic 协议层
│   ├── router.rs           # 端点装配
│   ├── middleware.rs       # 认证、RPM 计数、用量追踪
│   ├── handlers/           # post_messages（/v1）、post_messages_cc（/cc/v1）
│   ├── converter/          # 请求转换（含 drift_diag / prefix_diag 缓存诊断）
│   ├── stream/             # SSE 状态机（state、context、thinking、calib、credits_footer、echo_guard）
│   └── types.rs / websearch.rs
├── openai/                 # OpenAI 兼容层（chat_request / chat_response / responses_*）
├── codex/                  # 直连分流、账号池、OAuth、协议适配与官方统计
├── redact/                 # 请求脱敏和响应还原
├── kiro/                   # Kiro API 客户端
│   ├── provider/           # HTTP 发送 + 重试 + 故障转移（全局并发 50 / 单账号 20）
│   ├── token_manager/      # 多账号 token 池（刷新、负载均衡）
│   ├── model/              # 请求/响应/事件/凭据类型
│   ├── parser/             # 私有二进制帧协议解码（CRC32 校验）
│   └── endpoint.rs         # 4 个限流桶（ide/runtime/codewhisperer/amazonq）
├── cache/                  # prompt cache 记账
│   ├── mod.rs              # 四层降级链 select_final_usage
│   ├── breakpoint.rs       # cache_control 断点模拟
│   ├── fingerprint.rs      # 账号级前缀指纹
│   ├── simulation.rs       # 比例兜底
│   └── cache_miss_diag.rs  # 命中率 <80% 时的失配诊断
├── model/                  # 通用数据模型
│   ├── config.rs           # 全局配置（apply_env_overrides）
│   ├── usage/              # aggregate / credential_stats / daily / export / outcome / pricing / pagination
│   ├── chat_session/、system_prompts/  # 对话会话、系统提示词预设与绑定
│   └── api_key.rs / rpm.rs / throttle_log.rs / failure_log.rs / geo.rs
├── admin/                  # Admin REST API
│   ├── handlers.rs + service.rs + router.rs + middleware.rs
│   ├── kiro_login/         # OAuth 登录：Social PKCE（social/pkce/jwt/session）+ 设备码（device）
│   └── api_keys.rs、api_keys/、changelog_data.rs、dump_handler.rs、types.rs
├── admin_ui/ + user_ui/    # rust-embed 嵌入前端路由
├── user/                   # 用户端 API
├── common/                 # 公共认证工具
├── token.rs                # tiktoken BPE 计数（全局单例）
├── http_client.rs          # reqwest Client 构建器（代理支持）
├── logging.rs + log_capture.rs   # 可热重载 tracing + 内存日志环
└── main.rs                 # 启动入口，注入运行时开关

web-ui/admin-ui/            # Admin 前端（React + Vite + Tailwind，CI 用 pnpm）
web-ui/user-ui/             # User 前端（React + Vite，CI 用 npm）
app/config/                 # 运行时配置（gitignore）
```

## 开发约定
- Rust 提交前运行 `cargo fmt --all -- --check`、`cargo clippy --all-targets` 和 `cargo test`。仅检查 Rust 时可用 `mkdir -p web-ui/admin-ui/dist web-ui/user-ui/dist` 建占位目录；发布前必须构建两个前端再执行 `cargo build --release`。
- 管理端在 `web-ui/admin-ui` 运行 `pnpm build`、`pnpm test`、`pnpm check:contrast`；用户端在 `web-ui/user-ui` 运行 `npm run build`。遵循 `DESIGN.md`，管理端同步中英文，验证移动端与桌面端。精确单测和本地启动见根目录 `CLAUDE.md`。
- **打 tag 必须同步版本号**：创建 vX.Y.Z tag 前先提交 `chore: 发布 vX.Y.Z`，同步 `Cargo.toml` version、`Cargo.lock`（`cargo check` 刷新）与 `src/admin/changelog_data.rs` 条目；CI `build.yaml` pre-check 校验不一致即失败
- 不引入新外部 crate（能用已有依赖解决的不新增）
  - **例外**：`crc32fast`（EventStream 帧的硬件加速增量 CRC32）；`hyper` / `hyper-util` / `tower-service` / `tokio-util` 原为 axum 间接依赖，提升为直接依赖以支持自实现 HTTP server 的优雅停机
  - `regex` 已作为直接依赖用于 `src/redact/` 的规则匹配。
  - `ip2region` crate 已移除，`src/model/geo.rs` 在本地查询 XDB。启用管理功能时每次启动后异步更新，失败沿用有效旧库，无库只显示 IP。`assets/ip2region_v4.xdb` 仅用于测试和基准。
- 改动局限于最小必要范围，不做无关重构
- 所有公开行为变更需同步更新单元测试（模块内 `#[cfg(test)]`，大型模块用例放所属模块的 `tests/` 子目录）
- Commit：Conventional Commits（feat/fix/refactor/docs/style/chore），提交信息用中文
- CI：`.github/workflows/test.yaml` 有 6 个任务（admin-ui / user-ui / rust-fmt / rust-clippy / rust-test / scripts）。覆盖率使用 `cargo llvm-cov --lcov --output-path lcov.info`，发布说明测试使用 `python3 scripts/test_extract_release_notes.py`。`build.yaml` 与 `docker-build.yaml` 支持推送 master、`v*` 标签和手动触发。

## 关键文件
| 文件 | 职责 |
|------|------|
| `src/main.rs`、`src/http_server.rs` | 装配共享状态、启动后台任务与有界停机 |
| `src/codex/mod.rs`、`src/codex/handlers.rs` | 上游分流、协议入口及最终账号记账 |
| `src/openai/handlers.rs` | 未直连请求的协议转换与响应封装 |
| `src/kiro/parser/` | Kiro 私有二进制帧协议解码（CRC32 校验） |
| `src/anthropic/converter/` | 协议转换 + JSON Schema 规范化 + 模型映射 |
| `src/anthropic/stream/` | Kiro events → Anthropic SSE 状态机 |
| `src/kiro/token_manager/` | 多账号 token 池 + 刷新 + 负载均衡 |
| `src/cache/mod.rs` | Prompt cache 记账四层降级链 |
| `src/model/config.rs` | 全局配置结构 + env overrides |
| `src/admin/kiro_login/` | Kiro OAuth 登录双链路（Social PKCE / 设备码） |
| `src/admin/changelog_data.rs` | 更新日志静态数据（发版须同步，否则 is_latest 高亮失效） |
| `docs/代码速查表.md` | 功能 → 代码位置速查表 |
