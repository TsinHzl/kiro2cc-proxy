# 项目上下文

## 技术栈
- 语言：Rust 2024 edition
- HTTP 框架：axum 0.8 + tokio 1.x（full features）
- HTTP 客户端：reqwest 0.12（stream、json、socks、rustls-tls）
- 序列化：serde / serde_json 1.0
- 日志：tracing + tracing-subscriber 0.3（env-filter，运行时可热重载）
- 同步：parking_lot 0.12、tokio::sync::Semaphore
- 安全：subtle 2.6（常量时间比较）、sha2、uuid 1.10
- 帧协议：crc 3（CRC32C）、bytes 1
- Token 计数：tiktoken-rs 0.12（cl100k_base BPE）
- 静态资源：rust-embed 8 + mime_guess 2
- CLI：clap 4.5
- 前端：React 18.3 + Vite + Tailwind 3.4（TypeScript）
- 构建：Cargo，release profile 启用 lto=thin + strip

## 架构概览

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

旁路：`src/openai/` 是外挂适配器，把 `/v1/chat/completions`、`/v1/responses` 翻译成 Anthropic Messages 后复用 `anthropic::handlers::post_messages`，响应再转回 OpenAI 格式，不改动 anthropic 模块任何实现。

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
│   ├── usage/              # accounting/aggregate/daily/export/pricing/pagination
│   └── api_key.rs / rpm.rs / throttle_log.rs / failure_log.rs / geo.rs / chat_session.rs
├── admin/                  # Admin REST API
│   ├── handlers/ + service.rs + router.rs + middleware.rs
│   ├── kiro_login/         # OAuth 登录：Social PKCE（social/pkce/jwt/session）+ 设备码（device）
│   ├── api_keys/、changelog_data/、dump_handler/、types/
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
- `cargo fmt` + `cargo clippy` clean 后才可提交
- **打 tag 必须同步版本号**：创建 vX.Y.Z tag 前先提交 `chore: 发布 vX.Y.Z`，同步 `Cargo.toml` version、`Cargo.lock`（`cargo check` 刷新）与 `src/admin/changelog_data.rs` 条目；CI `build.yaml` pre-check 校验不一致即失败
- 不引入新外部 crate（能用已有依赖解决的不新增）
  - **例外**：`crc32fast`（EventStream 帧的硬件加速增量 CRC32）；`hyper` / `hyper-util` / `tower-service` / `tokio-util` 原为 axum 间接依赖，提升为直接依赖以支持自实现 HTTP server 的优雅停机
  - `ip2region` crate 已移除，IP 归属地改为 `src/model/geo.rs` 自实现 XDB 查询（数据内嵌 `assets/ip2region_v4.xdb`），历史背景见 `openspec/archive/2026-08-05-server-side-ip-geolocation/`
- 改动局限于最小必要范围，不做无关重构
- 所有公开行为变更需同步更新单元测试（模块内 `#[cfg(test)]`，大型模块用例放所属模块的 `tests/` 子目录）
- Commit：Conventional Commits（feat/fix/refactor/docs/style/chore），提交信息用中文
- CI：`test.yaml` 5 个并行 job（admin-ui / user-ui / rust-fmt / rust-clippy / rust-test）；`build.yaml` 与 `docker-build.yaml` 由 push master 与 `v*` tag 触发

## 关键文件
| 文件 | 职责 |
|------|------|
| `src/kiro/parser/` | Kiro 私有二进制帧协议解码（CRC32 校验） |
| `src/anthropic/converter/` | 协议转换 + JSON Schema 规范化 + 模型映射 |
| `src/anthropic/stream/` | Kiro events → Anthropic SSE 状态机 |
| `src/kiro/token_manager/` | 多账号 token 池 + 刷新 + 负载均衡 |
| `src/cache/mod.rs` | Prompt cache 记账四层降级链 |
| `src/model/config.rs` | 全局配置结构 + env overrides |
| `src/admin/kiro_login/` | Kiro OAuth 登录双链路（Social PKCE / 设备码） |
| `src/admin/changelog_data.rs` | 更新日志静态数据（发版须同步，否则 is_latest 高亮失效） |
| `docs/代码速查表.md` | 功能 → 代码位置速查表 |
