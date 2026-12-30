# 项目上下文

## 技术栈
- 语言：Rust 2024 edition
- HTTP 框架：axum 0.8 + tokio 1.x（full）+ hyper 1；`src/http_server.rs` 管理连接与停机
- HTTP 客户端：reqwest 0.12（stream、json、socks、rustls-tls）
- 序列化：serde / serde_json 1.0
- 日志：tracing + tracing-subscriber 0.3（env-filter，运行时可热重载）
- 同步：parking_lot 0.12、tokio::sync::Semaphore
- 安全与编码：subtle 2.6（常量时间比较）、sha2 0.10、uuid 1.10、base64 0.22、regex 1
- 帧协议：AWS Event Stream，CRC32（ISO-HDLC），使用 crc32fast 1 和 bytes 1
- Token 计数：tiktoken-rs 0.12（cl100k_base BPE）
- 静态资源：rust-embed 8 + mime_guess 2
- CLI：clap 4.5
- 前端：React 18.3、TypeScript 5.6、Vite 5.4、Tailwind 3.4、TanStack Query 5；管理端用 i18next 管理中英文
- 构建：Cargo（Rust stable），release profile 启用 lto=thin + strip。CI 使用 Node.js 22、pnpm 9 和 Python 3；管理端锁文件为 `pnpm-lock.yaml`，用户端为 `package-lock.json`。
- 目标平台：macOS arm64/x64、Windows x64、Linux 和 Docker；仓库未声明最低操作系统版本。

## 架构约定

`src/main.rs` 创建共享状态。`adminPsw` 非空时才加载 `ApiKeyManager` 和 `UsageTracker`，并挂载 `/api/admin`、`/admin`、`/api/user`、`/user`。客户端持管理端创建的 API Key，使用 `x-api-key` 或 `Authorization: Bearer`；未启用管理功能时探活可用，但受保护的推理路由返回 401。

管理端 API 使用管理密码，用户端受保护接口使用客户端 Key。配置键和管理端 JSON 通常用 camelCase，Rust 内部字段用 snake_case。启动时先读配置，再应用 `Config::apply_env_overrides`；热更新需核对对应管理接口，不能只改配置结构。

### 推理选池与模型发现

四个入口 `/v1/messages`、`/cc/v1/messages`、`/v1/chat/completions`、`/v1/responses` 先由 `src/anthropic/middleware.rs` 校验 Key、额度和绑定，再用原始请求体调用 `src/codex/mod.rs::route`。只有 `Ok(None)` 进入 Kiro，不能先做 OpenAI 别名映射再选池。

- 未绑定或仅绑定 Kiro 的 Key 走 Kiro；请求 Codex 独占型号返回 403。历史混绑 Key 在中间件返回 403，需先改为单池绑定。
- 显式绑定 Codex 的 Key 只使用绑定范围内的账号。模型不支持返回 403；`codexEnabled` 关闭（默认）或绑定范围内无启用账号返回 503。开启隐私脱敏时直连推理返回 503，不回退到 Kiro。
- 模型列表和详情共用 `models_for_key`。Kiro 动态刷新失败时依次使用旧缓存、静态表，再过滤独占型号。Codex 返回支持表或空列表，不合并 Kiro 条目。管理端账号模型清单另取实际目录与支持表的交集。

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

- 重试预算为 `min(有效池大小 × 3, 9)`。端点级 429 只封对应账号和端点 30 秒，账号级 429 不封端点。网络发送失败会优先避开当前账号。端点避让无替代时可回退；刷新 429 则在同轮选号中持续排除该账号，不累计刷新失败。绑定候选耗尽时不得把空列表传给全池选择器。
- 区分 HTTP 总超时 1,000 秒、读空闲超时 `upstreamReadTimeoutSecs`（默认 300 秒，0 关闭，重启生效）和 `/cc/v1/messages` 的 Kiro 流式全局截止时间。普通 `/v1/messages` 没有最后一层限制。工具参数拼接后不是合法 JSON 时，非流式返回 502，已开始的流发送错误事件。
- 思考控制只选一条路径：`enabled` 使用文本标签，支持原生字段的 Claude `adaptive` 使用 `reasoningContentEvent`，Claude 4.5 回退文本协议；按实际选中账号的 `thinkingAdaptive` 裁决。WebSearch 续轮保持首轮账号范围和系统提示词快照。

### 管理端生图

- `/api/admin/image-studio/` 使用管理密码而非客户端 Key。鉴权后先检查 Codex 开关（关闭返回 403）、存储状态（未就绪返回 503），再对新生成请求检查脱敏开关（开启返回 503）。脱敏不阻止已有模板与历史管理。出队和上游重发前再次确认允许生成。
- 创建任务先保存 `queued` 再异步执行，最多 20 个在途任务、2 个并发生成，上游调用总时限 600 秒。`src/codex/image_gen.rs` 区分文本驱动与图像工具模型；仅明确拒绝当前驱动的 HTTP 400 才触发驱动回退。流式响应缓冲上限 32 MiB，累计响应上限 96 MiB。合并去重后校验 Base64、图片头与尺寸，至少一张有效才记 Codex 账号成功，不扣客户端 Key 额度。
- 历史按任务数保留，创建时上限 1,000 条，不按天过期。`image_studio/` 内的 `jobs.json` 只存任务元数据和可选的 `pendingDeletes`，产出图片在 `assets/`，不保存参考图原文。启动时先校验索引、资产归属与文件名，再将中断任务标为失败。索引异常时不清理图片；删除先记录待删项再删文件，失败可用原 ID 或重启重试。模板在 `templates.json`，两个独立计数器用于防止编号复用。
- 管理端由 `image-studio-page.tsx` 协调提交、轮询和列表。生成与重跑共享提交锁，不自动发送隐藏参考图；有活跃任务且页面可见时每 4 秒轮询。收藏使用 `PUT /api/admin/image-studio/templates/{id}/favorite` 只更新收藏状态。鉴权图片禁止 HTTP 缓存，缩略图按需加载，最后一个引用释放时取消请求或撤销 Blob URL。
- 当前前后端默认模型为 `gpt-image-2.6-sunburst`，与 `openspec/specs/image-generation/spec.md` 中的 `gpt-image-2` 不一致。修改默认值时核对 `src/image_studio/model.rs`、管理端 `image-studio-models.ts` 和对应测试，不要按旧示例直接改回。

### 缓存、用量与状态

- 保持 `history[0]` 和会话派生稳定。`select_final_usage` 依次采用上游计量、前缀估算、账号指纹、比例兜底。开启 `promptCacheAccounting` 后，按 API Key 和映射后的 Kiro 模型模拟断点，成功后提交；不要将模拟命中率当作真实成本。
- 会话优先取请求体标识（Claude Code 的 `metadata.user_id`；OpenAI 的 `prompt_cache_key` 优先于 `user`），其次 `X-Session-Id`、`X-Conversation-Id`，最后按系统提示、工具名与首条消息派生。改动会影响粘性选号和上游缓存。
- `clientTokenScale` 默认 1，仅缩放 Kiro 客户端输入及缓存上报，不改变模型窗口、输出或代理计费。启动优先级从高到低为 `CLIENT_TOKEN_SCALE`、`CLIENT_TOKEN_PASSTHROUGH`、`clientTokenScale`、`clientTokenPassthrough`。按模型统计时用来源区分同名模型，`kiroCredits` 只汇总 Kiro。
- Codex 成功请求按最终账号记账，`CodexIdentity` 同时包含编号和创建时间。`calculate_codex_cost` 复用 `codex_model_pricing`，普通输入扣除缓存读取；本地统计按北京时间，官方统计按 UTC。官方「今日」从 7 天历史中过滤当天，周期估算仍用完整窗口。
- `--config` 的父目录保存 API Key、用量、Codex 账号、会话、缓存快照和 `image_studio/`；`--credentials` 的父目录保存 Kiro 统计、编号、余额缓存和模型登记记录。本地脚本默认使用 `app/config/`，Compose 挂载 `./data:/app/config`。数据不跟随可执行文件；清理未跟踪文件前核对当前分支的忽略规则。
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
├── codex/                  # 按 Key 选池、OAuth、协议适配、官方统计及生图上游
├── image_studio/           # 生图门控、任务编排、模板、历史与资产删除重试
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
│   ├── client_token_scale.rs  # 客户端输入和缓存 Token 上报比例
│   ├── usage/              # aggregate / credential_stats / daily / export / outcome / pricing / pagination
│   ├── chat_session/、system_prompts/  # 对话会话、系统提示词预设与绑定
│   └── api_key.rs / rpm.rs / throttle_log.rs / failure_log.rs / geo.rs
├── admin/                  # Admin REST API
│   ├── handlers.rs + service.rs + router.rs + middleware.rs
│   ├── kiro_login/         # OAuth 登录：Social PKCE（social/pkce/jwt/session）+ 设备码（device）
│   └── api_keys.rs、api_keys/、changelog_data.rs、dump_handler.rs、types.rs
├── admin_ui/ + user_ui/    # rust-embed 嵌入前端路由
├── user/                   # 用户端 API
├── common/                 # 公共认证、阻塞 I/O 调度与原子文件写入
├── token.rs                # tiktoken BPE 计数（全局单例）
├── http_client.rs          # reqwest Client 构建器（代理支持）
├── logging.rs + log_capture.rs   # 可热重载 tracing + 内存日志环
└── main.rs                 # 启动入口，注入运行时开关

web-ui/admin-ui/            # Admin 前端（React + Vite + Tailwind，CI 用 pnpm）
web-ui/user-ui/             # User 前端（React + Vite，CI 用 npm）
app/config/                 # 本地脚本的运行时数据目录，不是构建产物
```

## 开发约定
- Rust 提交前运行 `cargo fmt --all -- --check`、`cargo clippy --all-targets` 和 `cargo test`。仅检查 Rust 时可用 `mkdir -p web-ui/admin-ui/dist web-ui/user-ui/dist` 建占位目录；发布前必须构建两个前端再执行 `cargo build --release`。
- 管理端在 `web-ui/admin-ui` 运行 `pnpm build`、`pnpm test`、`pnpm check:contrast`；用户端在 `web-ui/user-ui` 运行 `npm run build`。遵循 `DESIGN.md`，管理端同步中英文，验证移动端与桌面端。精确单测和本地启动见根目录 `CLAUDE.md`。
- 管理端 Vite 将 `/api`、`/v1` 转到 `localhost:5678`，用户端只将 `/api` 转到 `localhost:8080`。两端构建均先执行 `tsc -b`。并行测试有端口或缓存冲突时，在管理端运行 `node --test --test-concurrency=1 scripts/*.test.mjs`。
- 生图后端联测从根目录运行 `cargo test --quiet -- codex::image_gen image_studio`，管理端运行 `node --test scripts/image-studio.test.mjs`。使用临时存储和本地模拟上游；改动进程级开关的测试参考 `run_in_child` 或 `KIRO_CONFIG_ENV_TEST_CHILD`。
- 新配置同步 `config.example.json`；模型、配置及端点变更核对两份 README、`docs/使用指南.md` 与 `web-ui/admin-ui/src/components/docs/`。能力规范在 `openspec/specs/`，进行中的变更在 `openspec/changes/`，历史归档另见 `openspec/changes/archive/` 和 `openspec/archive/`。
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
| `src/anthropic/handlers/models.rs`、`src/codex/models.rs` | 按 Key 返回模型目录，区分共享与独占型号 |
| `src/codex/image_gen.rs`、`src/image_studio/service.rs` | 生图驱动回退、SSE 解析、队列与图片落盘 |
| `src/image_studio/store.rs`、`src/image_studio/store/deletion.rs` | 索引校验、启动恢复、待删记录和重试 |
| `web-ui/admin-ui/src/components/image-studio/`、`web-ui/admin-ui/src/api/image-studio.ts` | 创作、模板、历史及鉴权图片生命周期 |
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
