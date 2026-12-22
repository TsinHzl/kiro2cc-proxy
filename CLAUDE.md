# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 项目概述

kiro2cc-proxy 是一个 Rust 2024（axum 0.8 + tokio + reqwest）代理。客户端协议和上游账号池是两个独立维度：Anthropic Messages、OpenAI Chat Completions 和 Responses 默认经 Kiro，也可直连 Codex。管理端和用户端用 React + Vite，发布时由 rust-embed 嵌入同一个二进制。

## 常用命令

以下命令从仓库根目录运行。CI 使用 Rust stable、Node.js 22、pnpm 9 和 Python 3。只做 Rust 检查时可建空 `dist`；需要打开页面或打包时，必须先构建两个前端。debug 从磁盘读取构建产物，release 在编译时嵌入。

```bash
# 仅 Rust：没有前端产物时先创建占位目录（不清空现有产物）
mkdir -p web-ui/admin-ui/dist web-ui/user-ui/dist
cargo check
cargo build
cargo fmt --all -- --check
cargo clippy --all-targets
cargo test
cargo test codex
cargo test admin::api_keys::usage_stats_tests::codex_today_returns_one_calendar_day -- --exact

# 前端：与 CI 一致。两个 build 都先执行 tsc -b
(cd web-ui/admin-ui && pnpm install && pnpm build)
(cd web-ui/user-ui && npm install && npm run build)
(cd web-ui/admin-ui && pnpm test && pnpm check:contrast)
(cd web-ui/admin-ui && node --test scripts/codex-files.test.mjs)
(cd web-ui/admin-ui && node --test --test-name-pattern='预览和回导限制含边界值' scripts/codex-files.test.mjs)

# 前端开发服务器：按需在独立终端启动
(cd web-ui/admin-ui && pnpm dev)
(cd web-ui/user-ui && npm run dev)

# 后端：复用本地脚本的配置目录；前端构建完成后才能打包完整 UI
cargo run -- --config app/config/config.json --credentials app/config/credentials.json
cargo build --release

# 发布脚本测试、覆盖率（需 cargo-llvm-cov 和 llvm-tools-preview）、性能基准
python3 scripts/test_extract_release_notes.py
cargo llvm-cov --lcov --output-path lcov.info
cargo test --release perf_bench::run_all_benchmarks -- --ignored --nocapture
```

完整构建：macOS 用 `./build-mac.sh`，Windows PowerShell 用 `.\build-windows.ps1`。两者均用 npm 构建前端，再执行 Rust release 构建；macOS 脚本按哈希复用未变的 `dist`。已有 `app/config/config.json` 时可用 `./run-debug-mac.sh` 调试，默认 `RUST_LOG=debug`。

**启动脚本会终止占用配置端口的进程**，不区分是否属于本项目。确认端口归属后再用 `./run-local-service-mac.sh` 或 `.\run-local-service-windows.ps1`（首次有配置向导）；`./build-and-run-mac.sh` 和 `.\build-and-run-windows.ps1` 也会调用它们。只需验证编译时用构建命令，不跑启动脚本。

环境变量测试沿用 `src/model/config.rs` 中 `KIRO_CONFIG_ENV_TEST_CHILD` 的子进程重执行方式，避免在并行测试进程内调用 `set_var`。基准文件 `src/perf_bench.rs` 也提供测试用 EventStream 帧构造器。

前端联调注意 vite 代理端口不一致：`web-ui/admin-ui` 代理 `/api`、`/v1` → `localhost:5678`；`web-ui/user-ui` 只代理 `/api` → `localhost:8080`，与后端实际端口不符时需改 `vite.config.ts`。

## 架构

### 请求入口与上游选择

`src/main.rs` 装配共享状态：Admin 测试连接与推理请求共用同一 `Arc<KiroProvider>`，否则会分裂并发信号量和端点限流桶。Codex 账号池始终加载，`codexEnabled`（默认关闭）控制是否参与分流。

`src/anthropic/router.rs` 的 `/v1` 和 `/cc/v1` 受保护路由共用 `auth_middleware`。客户端使用 `x-api-key` 或 `Authorization: Bearer` 传入 API Key，不是管理密码。中间件检查有效期、额度和绑定，生成 `ApiKeyContext`；绑定的系统提示词在请求作用域内生效，WebSearch 续轮通过 `handlers/bridge.rs` 传递首轮快照。

- `src/anthropic/` — 协议层：`router.rs`（端点装配）、`middleware.rs`（认证/RPM/用量）、`handlers/`（`post_messages`、`post_messages_cc`、`nonstream`、`stream`、`helpers`）、`converter/`（请求转换）、`stream/`（SSE 状态机）、`types.rs`、`websearch.rs`
  - `stream/` 内部：`state.rs`（状态流转）、`context/`（流式请求上下文与 usage 聚合）、`thinking*.rs`（thinking 标签重建）、`calib.rs`（客户端 token 展示口径）、`credits_footer.rs`（会话 credits 汇总，opt-in）、`echo_guard.rs`（剔除模型回声的 system-reminder）
- 四个推理入口 `post_messages`、`post_messages_cc`、`post_chat_completions`、`post_responses` 先用原始请求体调用 `src/codex/mod.rs::route`。开关开启、模型命中 `codex/models.rs` 且有未禁用账号时，直接进入 Codex；`service.rs::send` 再按 `bound_codex_ids` 选账号。仅绑定 Codex 的 Key 不能回退到 Kiro。
- 未直连时，`src/openai/handlers.rs` 将 Chat/Responses 转为 Messages，经 `forward_to_anthropic` 调用 `post_messages_inner`，不再次分流。`ApiProtocol::OpenAi` 保留用量来源，响应还原客户端模型名。修改适配时同时检查流式与非流式返回。
- `src/kiro/` — 上游客户端：`provider/`（发送、重试、故障转移、并发信号量）、`token_manager/`（多账号池、保活）、`parser/`（二进制帧解码）、`model/`（请求/事件/凭据类型）、`endpoint.rs`（4 个限流桶）
- `src/cache/` — prompt cache 记账：`mod.rs`（四层降级链 `select_final_usage`）、`fingerprint.rs`（账号级前缀指纹）、`breakpoint.rs`（cache_control 断点模拟）、`simulation.rs`（比例兜底）、`cache_miss_diag.rs`（credits 反推命中率 <80% 时的失配诊断）
- `src/model/` — 配置、API Key、用量、RPM、限流/失败日志、geo、chat_session；`usage/` 子模块拆 `aggregate`/`daily`/`export`/`outcome`/`pagination`/`pricing`
- `src/admin/` + `src/admin_ui/` → `/api/admin`、`/admin`；`src/user/` + `src/user_ui/` → `/api/user`、`/user`
  - `admin/kiro_login/` — Kiro OAuth 登录双链路：Social（Google / GitHub）PKCE 授权 + AWS Builder ID / Enterprise 设备码授权。产物只有 accessToken / refreshToken，落库后由既有 `token_manager::refresh` 接管，本模块不参与后续刷新
- `src/token.rs`（tiktoken 计数）、`src/http_client.rs`（reqwest Client/代理）、`src/logging.rs` + `src/log_capture.rs`（可热重载 tracing 与内存日志环）、`src/common/`
- `web-ui/admin-ui`、`web-ui/user-ui` — React + Vite + Tailwind 源码，dist 由 rust-embed 内嵌

**前缀漂移诊断（只读、不影响请求内容）**：`src/anthropic/converter/drift_diag.rs` 观测 history[0] 稳定系统块指纹；`prefix_diag.rs` 观测 tools 与 history[1..] 的前缀一致性。排障 prompt cache 未命中时先看这两处 INFO 日志（`[exp2] history[0] first`、`[prefix-drift]`）。

端点装配（`src/anthropic/router.rs` + `src/main.rs`）：`/v1/models`、`/v1/models/{model_id}`、`/v1/messages`、`/v1/messages/count_tokens`、`/v1/chat/completions`、`/v1/responses`、`/cc/v1/messages`（300s deadline）、`/cc/v1/messages/count_tokens`；公开 `GET /`（HEAD 探活）、`/v1/ping`、`/api/hello`；`admin_psw` 非空时再挂 `/api/admin`、`/admin`、`/api/user`、`/user`。

### Kiro 请求链路（不含 Codex 直连）

```
Client (Anthropic format)
  │
  ▼
src/anthropic/middleware.rs   ← API Key / 子 Key 认证（额度检查）、RPM 计数、用量追踪
  │
src/anthropic/handlers/      ← /v1/messages 直通流式（post_messages.rs）；/cc/v1/messages 额外带 300s 全局 deadline（post_messages_cc/）
  │
src/anthropic/converter/      ← Anthropic → Kiro 协议转换（model.rs 模型映射、fields.rs additionalModelRequestFields、
  │                              JSON Schema 规范化、session.rs 派生 agentContinuationId）
  │
src/kiro/provider/            ← HTTP 发送 + 多账号故障转移（每凭据最多 3 次重试，单请求总共 9 次，
  │                              全局并发 50 / 单账号并发 20，Semaphore）+ 统一上游超时 1000s（UPSTREAM_TIMEOUT_SECS）
  │
src/kiro/token_manager/      ← MultiTokenManager（types.rs）：OAuth token 刷新、priority（默认）/ balanced 轮询负载均衡
  │
  ▼  (AWS Event Stream 二进制帧协议)
src/kiro/parser/              ← 二进制帧解码（frame/decoder/header/crc，CRC32 ISO-HDLC 校验）
  │
src/anthropic/stream/         ← Kiro 事件 → Anthropic SSE 状态机（thinking 标签重建、usage 校准）
  ▼
Client (Anthropic SSE format)
```

### 关键设计点

- **模型发现与请求分流不同**：`GET /v1/models` 优先用 Kiro 的有效缓存，刷新失败时先用旧缓存，再回退到 `build_model_list()`。启用 Codex 且有未禁用账号时，`get_models` 用 Codex 模型表替换同名项。管理端的 Codex 列表则由 `AccountModels::from_catalog` 取实际账号清单与支持表的交集。
- **Codex 用量归属**：`src/codex/handlers.rs::finish` 按最终账号记录成功请求；`CodexIdentity` 用编号和创建时间区分账号，不能只按编号聚合。`src/model/usage/credential_stats/codex.rs` 按北京时间聚合本地用量；`src/codex/service/official.rs` 返回 UTC 日汇总，管理端「今日」从 7 天数据中过滤 UTC 当天，周额度估算仍用完整窗口。
- **Kiro 上游 4 个端点对应 4 个独立限流桶**（`src/kiro/endpoint.rs`）：ide / runtime / codewhisperer / amazonq；桶级 429 状态按 `(credential_id, endpoint)` 二元组隔离在 `EndpointBucketRegistry`，单次 429 封禁 30s。重试先在同一账号内轮询端点、再换账号：`provider/retry.rs::select_endpoint` 以 `attempt % 端点数` 为起点轮询并跳过被封禁的桶（不消耗切账号配额）；默认序 ide → runtime → codewhisperer → amazonq，账号 `endpoint` 字段可声明首选（`credentials/methods.rs::effective_endpoints`）。
- **模型映射按关键词**（`converter/model.rs::map_model`）：请求模型名含 `sonnet`/`opus`/`haiku`/`gpt`/`fable` 等关键词即路由到对应 Kiro 模型，版本号（如 4.5、4.6、4.7、4.8、5、5.5、5.6）决定具体代际；未明确指定版本时 opus 兜底 4.6；未命中关键词的模型 ID 剥离 `-thinking` 后透传。
- **OpenAI 层是另一套映射**（`src/openai/model_map.rs::map_model`）：只处理客户端模型的请求方向（`gpt-5-codex` / `gpt-5.1-codex` → `gpt-5.6-terra`、`gpt-5.1-codex-max` → `gpt-5.6-luna`；`gpt-5.6-` / `gpt-6.` / `gpt-6-` / `claude-` 前缀透传；未知 `gpt-*` 兜底 terra 并 WARN），响应体 `model` 必须回写客户端原始名，否则 Codex 告警。改模型路由时两处都要看。
- **新增 Kiro 模型**：核对 `converter/model.rs::map_model`、`handlers/models.rs::build_model_list`、`converter/fields.rs::model_max_output_tokens`、`converter/thinking.rs::additional_fields_skipped`、`cache/breakpoint.rs::min_cacheable_tokens`。`model/usage/pricing.rs` 的 Kiro 用量估算与 `admin/model_pricing.rs` 的 Kiro 展示价分开维护。
- **新增 Codex 模型**：核对 `src/codex/models.rs::MODELS` 和 `src/admin/model_pricing.rs::codex_model_pricing`。后者不只用于展示，`src/model/usage/pricing.rs::calculate_codex_cost` 也读取它；普通输入需扣掉缓存读取，未收录的模型估算为 0。
- **模型名含 `thinking` 时覆写 thinking 配置**（`handlers/helpers.rs::override_thinking_from_model_name`）：opus 4.6+ 覆写为 adaptive（并补 `output_config.effort=high`），其余为 enabled，budget 固定 20000。
- **thinking 走两条互斥轨道，不得叠加**：`enabled` 由 `converter/thinking.rs::generate_thinking_prefix` 在 history[0] 注入 `<thinking_mode>enabled</thinking_mode><max_thinking_length>N</max_thinking_length>` 文本标签，`stream/thinking*.rs` 再从文本流重建 thinking 块；`adaptive` 在支持原生字段时不注入标签，由 `converter/fields.rs` 写入原生 `thinking: {type: adaptive}`，上游以 `reasoningContentEvent` 返回（`stream/context/native.rs`）；Claude 4.5 不接受原生字段，`adaptive` 回退至相同的 `enabled` 文本协议，预算缺省 20000、显式值上限 24576。账号级 `thinkingAdaptive` 开关在 provider 层按实际选中账号裁决（`helpers.rs::resolve_effective_thinking`），converter 层不持有凭据，账号关闭时同样剥离回退标签。对已走文本协议的请求叠加原生字段会让两套控制信号同时出现、客户端规则遵从度回退（v3.4.1 实测）；`gpt-5.6-luna` 两轨都不走（上游恒返回 `thinking=0`）。
- **additionalModelRequestFields 有"模型代际 × 字段"约束矩阵**：max_tokens 下限 1024 对全部 Claude 代际生效，上限按代际分 128K/64K 档；4.5 代际与 qwen3-coder-next / glm-5 / deepseek-3.2 / minimax-m2.5 / kimi-k3 / grok-4.7 / amazon-ergo 整体跳过该字段（`converter/thinking.rs::additional_fields_skipped`；minimax-m2.1 是不跳过的对照组）；Claude 系发 `output_config.effort`（兜底 `low`，为压 TTFB 从 high 下调），GPT 系改发 `reasoning.effort`（兜底 `high`）；OpenAI 层的 low / medium / high 推理强度会原样写入这两个字段。详见 `converter/fields.rs::build_additional_model_request_fields` 注释与 `docs/源码全景解析.md` 难点 8。
- **Prompt cache 用量四层降级链**（`src/cache/mod.rs`）：metering 真值 → `token::count_prefix_tokens` 前缀估算 → fingerprint 前缀指纹追踪（账号级）→ 比例模拟兜底。
  开启 `promptCacheAccounting` 时，前缀估算被 `src/cache/breakpoint.rs` 的 cache_control 断点模拟取代（按 API Key + Kiro 模型 ID 隔离，直接解析原始 body，plan → 上游成功后 commit；本地模拟，不代表 Kiro 真实成本）。
- **Token 计数用 tiktoken cl100k_base BPE**（`src/token.rs`，全局单例）。`stream/calib.rs` 的 `CLIENT_TOKEN_DISPLAY_SCALE`（0.6657）是配合旧公式校准的显示缩放系数，控制客户端 auto-compact 触发时机——改动 token 口径时需评估是否需重新校准。
- **校准工具**：`scripts/calibrate_kref.py` 从日志 `[usage] 入库` 行反推 sonnet/opus 真实 k_ref；`test-cache.sh` 用 admin API 的 `creditsUsed` 反算实测缓存命中率（区别于代理模拟值）。
- **history[0] 冻结是 prompt cache 的命脉**：系统提示中的 `cch=` 计费哈希规范化（`normalize_billing_header`）、`agentContinuationId` 由 conversationId 派生、标题生成请求隔离等机制都为让 history[0] 跨请求逐字节稳定。改动 converter 中系统提示/历史消息构建时必须保持这些不变量，否则 Kiro 侧缓存全量失效。
- **会话 ID 决定 agentContinuationId 与 sticky 账号绑定，取值有优先级**（`converter/session.rs`、`handlers/helpers.rs`）：请求体里的可解析会话（Claude Code `metadata.user_id`；OpenAI 端点 `prompt_cache_key` 优先、其次 `user`）→ 请求头 `X-Session-Id` / `X-Conversation-Id` → 按 system + 工具名 + 首条消息派生。显式标识无状态：本身是 UUID 则归一为 v4，否则 SHA-256 派生（取前 256 字符）。改动取值顺序会让存量客户端的会话 ID 变化一次，当轮上游缓存不命中。

### 配置与运行时

- 直接启动默认读工作目录的 `config.json` 和 `credentials.json`，监听 `127.0.0.1:8080`。配置字段为 camelCase，参考 `config.example.json`；`Config::apply_env_overrides` 再应用 `ADMIN_PSW`、`PORT`、`PROXY_URL` 等环境变量。本地脚本使用 `app/config/`，向导默认端口 `5678`；Compose 将宿主机 `./data` 挂到 `/app/config`。
- `adminPsw` 缺失或全为空白时，管理端和用户端的 API/UI 都不挂载，`ApiKeyManager` 和 `UsageTracker` 也不加载。此时探活可成功，但受保护路由仍返回 401。首次接入需设置管理密码、添加上游账号并在管理端创建客户端 API Key。
- `--config` 的父目录存放 API Key、用量、Codex 账号、日志、会话和缓存快照等。`--credentials` 的父目录由 `MultiTokenManager::cache_dir` 解析，存放 `kiro_stats.json`、`kiro_id_counter.json`、`kiro_balance_cache.json` 和 `kiro_model_seen.json`。两条路径可以分离；缺失或空的 Kiro 凭据文件按空账号池加载。
- `src/http_server.rs` 停止接收新连接后给在途连接 15 秒排空，`main.rs` 等待维护任务并刷新持久化状态。改动编号分配时保留启动期的历史用量和绑定编号校准，避免删除后复用旧 ID。

### 运行时行为开关（`Config` + `main.rs` 全局 setter）

这些开关多数由 `main.rs` 启动时注入 `anthropic::set_*` 全局变量（`cliProtocol` 例外：存于凭据/管理器层，设置页热切换），改相关逻辑前先确认开关语义，别把 opt-in 行为当默认：

| 字段（camelCase JSON） | 默认 | 作用 |
|---|---|---|
| `cliProtocol` | `true` | 上游请求改用 CLI 形态：`application/x-amz-json-1.0` + aws-sdk-rust UA、body origin 置 `KIRO_CLI`、剔除 history 中的 `modelId`（保留 `agentContinuationId` 以维持缓存稳定）；MCP 请求不受影响。kiro-cli 升级后若上游报 `UnsupportedClientVersionException`，同步更新 `kiro/provider/headers.rs` 的 `CLI_APP_VERSION` |
| `clientTokenPassthrough` | `true` | usage 1:1 上报真实值，绕过 `CLIENT_TOKEN_DISPLAY_SCALE` 缩放 |
| `outputTokensIncludeThinking` | `false` | 客户端 output_tokens 是否含 thinking（Anthropic 官方口径为包含） |
| `thinkingAsText` / `thinkingCollapse` | `true` / `true` | 出站 thinking 改写为 text 块 / 结束后折叠为可折叠块（仅 Claude Code 入口；回传历史时自动剥离，上游看不到） |
| `showSessionCredits` | `false` | 回复末尾附 turn/session credits 汇总（`stream/credits_footer.rs`） |
| `redactSecrets` / `redactPersonal` | `false` / `false` | 隐私脱敏：发往上游前把密钥类 / 个人信息类内容替换为确定性占位符 `{{KIND_xxxxxxxx}}`，响应（非流式、SSE、工具参数）自动还原；原文只存内存；开启但引擎不可用返回 503 不转发；Codex 直连路径尚不支持脱敏，开关开启时 Codex 模型请求返回 503。实现在 `src/redact/`，HMAC 密钥落 `redact.key`（已 gitignore） |
| `forwardSuggestionMode` | `false` | Claude Code 输入建议请求（末条含 `[SUGGESTION MODE`）默认拦截返回空、不转发不计费 |
| `writeChunkingMaxLines` | `300` | 工具参数分块写入行数上限；设 0 关闭，大块参数可能触发上游约 240s 重置 |
| `modelsOfficialAliases` | `false` | `/v1/models` 为点号 ID 追加连字符别名，供下游网关生成映射 |
| `promptCacheAccounting` | `false` | 用 cache_control 断点模拟取代前缀估算（`cache/breakpoint.rs`） |
| `dumpKiroBody` | `false` | 请求体落盘 `app/config/kiro-body-dump/`，排障用，用完关闭 |
| `debugLogs` / `logFile` | `false` / 无 | 三处日志共用同一可重载过滤器，运行时可热切换 |

## 开发约定（来自 openspec/project.md）

- 提交前用 `cargo fmt --all -- --check` 和 `cargo clippy --all-targets` 检查；需要改写格式时才运行 `cargo fmt`。
- **打 tag 必须同步版本号（强约束）**：创建 vX.Y.Z tag 前，必须先提交 `chore: 发布 vX.Y.Z`，同步更新 `Cargo.toml` 的 `version` 与 `Cargo.lock`（运行 `cargo check` 刷新），并同步更新 `src/admin/changelog_data.rs` 中的版本条目（否则 `is_latest` 高亮失效）。禁止在版本号未同步的情况下打 tag；CI `build.yaml` pre-check 会校验 tag 与 `Cargo.toml` version，不一致即失败；release notes 由 `scripts/extract_release_notes.py` 从 `changelog_data.rs` 提取，该版本缺失或条目解析失败同样在 pre-check 阶段失败
- 不引入新外部 crate（能用已有依赖解决的不新增）
  - **例外**：`crc32fast`（EventStream 帧的硬件加速增量 CRC32，`src/kiro/parser/`）；`hyper` / `hyper-util` / `tower-service` / `tokio-util` 原为 axum 的间接依赖，提升为直接依赖以支持自实现 HTTP server 的有界优雅停机（`src/http_server.rs`）；`regex` 原为间接依赖，提升为直接依赖用于隐私脱敏规则匹配（`src/redact/rules.rs`）
  - 使用 `src/model/geo.rs` 在本地查询 IP 归属地。启用管理功能时，服务每次监听成功后异步下载官方 IPv4 XDB，校验通过后替换同名文件。下载失败沿用有效旧库，无可用库时只显示 IP。`assets/ip2region_v4.xdb` 仅用于测试和基准。
- 改动局限于最小必要范围，不做无关重构
- 所有公开行为变更需同步更新单元测试（`#[cfg(test)] mod tests`；大型模块用例放所属模块的 `tests/` 子目录，如 `src/anthropic/converter/tests/`）
- Commit 遵循 Conventional Commits（feat/fix/refactor/docs/style/chore），提交信息用中文
- CI：`.github/workflows/test.yaml` 已拆成 6 个并行 job —— `admin-ui`（pnpm install/build/test/check:contrast）、`user-ui`（npm install/build）、`rust-fmt`、`rust-clippy`（`cargo clippy --all-targets`；只建空 `dist` 占位目录即可过 rust-embed）、`rust-test`（`cargo llvm-cov` 上传 codecov）、`scripts`（`python3 scripts/test_extract_release_notes.py`）；`build.yaml`（tag 构建 macOS arm64/x64 + Windows 产物，pre-check 校验 tag 与 `Cargo.toml` version 一致且 release notes 可提取）、`docker-build.yaml`

## 深入文档

- `README.md` / `README.en.md` — 用户向文档（模型映射表、配置字段表、部署与排障）；同类内容还存在于 `docs/使用指南.md` 与 Admin 内置使用文档页（`web-ui/admin-ui/src/components/docs/*.ts`，中英内联），改模型映射 / 配置字段 / 端点时一并核对
- `docs/源码阅读路线图.md` — 新手从零到精通的源码阅读路径（五阶段学习路线）
- `docs/源码全景解析.md` — 全链路深度解析 + 8 个难点攻坚记录（二进制帧协议、thinking 标签检测、prompt caching、tiktoken 等）
- `docs/代码速查表.md` — 功能 → 代码位置速查表
- `DESIGN.md` — 前端（admin-ui / user-ui）硬约束：设计令牌双轨、Tailwind 原子类优先、共享原语清单、i18n zh/en 同步、>=1024px 桌面零回归、对比度审计；改前端前必读
- 文档时效性：`docs/代码速查表.md`、`docs/源码全景解析.md` 中部分路径仍是拆分前的单文件写法（如 `src/kiro/provider.rs`、`src/anthropic/converter.rs`、`src/model/usage.rs`），以实际源码树为准；`docs/高并发优化状态报告.md` 已废弃（所述分支未合并）
- `docs/Kiro缓存与状态管理解析.md`、`docs/Claude_Code_提示词缓存分析.md` — prompt cache / 状态管理专题
- `docs/troubleshooting/`、`docs/部署指南_*.md` — 排障与部署（VPS / Zeabur / NewAPI）
- `scripts/test-cache-effectiveness.sh` — 受控实验：同一 session 连发两条相同请求，对比日志 `[usage] 入库` 的 `effective_rate`（反算实测命中率的是根目录 `test-cache.sh`）
- `openspec/project.md` — 项目上下文与开发约定；`openspec/specs/<capability>/spec.md` 为各能力现行规范（converter、anthropic-streaming、kiro-retry-concurrency、cache、openai-compat 等），`openspec/changes/<name>/` 为进行中变更、`archive/` 为已归档
- `.claude/skills/cache-credits-analyzer/` — 分析访问日志计算 prompt cache 节省 credits 的 skill

根目录 `AGENTS.md` 是本文件的逐字节镜像，已 gitignore（未纳管）；修改 `CLAUDE.md` 后需手动同步。
