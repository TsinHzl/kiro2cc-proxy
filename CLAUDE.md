# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 开发与验证

本仓库用 Rust 2024（axum、Tokio、reqwest）实现一个代理进程，提供 Anthropic Messages、OpenAI Chat Completions 和 Responses。客户端协议决定报文格式，API Key 绑定决定上游账号池。管理端与用户端是两个独立的 React/Vite 应用。

从仓库根目录执行以下命令。CI 使用 Rust stable、Node.js 22、pnpm 9 和 Python 3，见 `.github/workflows/test.yaml`。

```bash
# 仅检查 Rust 时，给 rust-embed 创建占位目录，不清空已有产物
mkdir -p web-ui/admin-ui/dist web-ui/user-ui/dist
cargo check
cargo build
cargo fmt --all -- --check
cargo clippy --all-targets
cargo test

# 查找完整测试名、按模块筛选、精确运行一个测试
cargo test -- --list
cargo test --quiet -- codex::image_gen image_studio
cargo test image_studio::handler::tests::gate_precedes_invalid_job_parameters -- --exact

# 首次安装与构建；两端 build 都先运行 tsc -b，没有独立 lint 脚本
(cd web-ui/admin-ui && pnpm install && pnpm build)
(cd web-ui/user-ui && npm install && npm run build)
(cd web-ui/admin-ui && pnpm test && pnpm check:contrast)
(cd web-ui/admin-ui && node --test scripts/image-studio.test.mjs)
(cd web-ui/admin-ui && node --test --test-name-pattern='planRerunFromJob' scripts/image-studio.test.mjs)
# 并行测试出现 Vite 端口或缓存冲突时串行复测
(cd web-ui/admin-ui && node --test --test-concurrency=1 scripts/*.test.mjs)

# 开发服务：按需在独立终端启动
cargo run -- --config app/config/config.json --credentials app/config/credentials.json
(cd web-ui/admin-ui && pnpm dev)
(cd web-ui/user-ui && npm run dev)

# 先构建两个前端再打包；覆盖率需 cargo-llvm-cov 和 llvm-tools-preview
cargo build --release
python3 -B scripts/test_extract_release_notes.py
cargo llvm-cov --lcov --output-path lcov.info
cargo test --release perf_bench::run_all_benchmarks -- --ignored --nocapture
```

调试版从磁盘读取 `dist`，发布版把两端产物嵌入二进制；空目录只能满足编译。整包构建用 `./build-mac.sh` 或 PowerShell `.\build-windows.ps1`，两者都用 npm 构建前端，区别于 CI 的管理端 pnpm。已有本地配置时可用 `./run-debug-mac.sh`。

注意 `./run-local-service-mac.sh` 和 `.\run-local-service-windows.ps1` 会终止配置端口上的进程，`build-and-run-*` 也会调用它们。先确认端口归属；只验证构建时不要启动。管理端 Vite 将 `/api`、`/v1` 转到 `localhost:5678`，用户端只将 `/api` 转到 `localhost:8080`。联调先核对各自的 `vite.config.ts` 和后端端口。

## 启动、权限与数据

- 直接运行默认读取工作目录的 `config.json`、`credentials.json`，监听 `127.0.0.1:8080`。本地脚本使用 `app/config/`，向导默认端口 `5678`；Compose 挂载 `./data:/app/config`。`src/main.rs` 先加载 camelCase 配置，再调用 `Config::apply_env_overrides`。默认值看 `src/model/config.rs`，热更新看管理端对应 handler。
- 首次接入按 `config.example.json` 设置 `adminPsw`，在 `/admin` 添加上游账号并创建客户端 API Key。密码为空白或缺失时，两套 UI 和 API 都不挂载，Key 管理器和用量追踪也不加载；`/v1/ping` 可用不代表推理可用。`/api/admin` 用管理密码，`/api/user` 的受保护路由和推理接口用客户端 Key。
- 运行时数据跟随参数路径，不跟随二进制。`--config` 父目录存放 Key、用量、Codex 账号、会话、缓存快照和 `image_studio/`；`--credentials` 父目录存放 Kiro 统计、编号和余额缓存。清理工作区或切换分支前保护这两处数据，尤其是旧分支可能未忽略的生图目录。
- 启动时用历史用量校准 Key 编号，用存量绑定校准 Codex 账号编号，防止删除后复用。`src/http_server.rs` 停止接收连接后最多排空 15 秒；`main.rs` 随后等待保活、在途刷新及维护任务再落盘，不能把 15 秒当作完整停机时限。

## 推理请求如何选池

`src/anthropic/router.rs` 的 `/v1` 和 `/cc/v1` 共用 `auth_middleware`。客户端用 `x-api-key` 或 `Authorization: Bearer`。中间件校验有效期、额度和绑定，生成 `ApiKeyContext`；历史混绑 Key 返回 403，需先保留一个池。WebSearch 续轮由 `handlers/bridge.rs` 携带首轮系统提示词快照与账号限制。

四个入口 `/v1/messages`、`/cc/v1/messages`、`/v1/chat/completions`、`/v1/responses` 在别名转换前用原始请求体调用 `src/codex/mod.rs::route`。同名模型不跨池，不能按模型名或协议猜测上游。

- 未绑定或只绑定 Kiro 的 Key 走 Kiro；请求 `codex_exclusive` 型号返回 403。OpenAI 请求在 `src/openai/handlers.rs` 转成 Messages，调用 `post_messages_inner` 而非再次分流。保留 `ApiProtocol::OpenAi` 和响应中的客户端原始模型名，流式与非流式都要核对。
- 只有显式绑定 Codex 账号的 Key 才能直连。模型不支持返回 403；`codexEnabled` 关闭（默认）或绑定范围内无启用账号返回 503，不回退。`src/codex/service.rs::send` 在绑定范围内选号；`handlers.rs::finish` 按最终账号记账。任一脱敏开关开启时，Codex 直连拒绝转发。
- 模型列表和详情共用 `src/anthropic/handlers/models.rs::models_for_key`。Kiro 使用动态目录，刷新失败依次回退旧缓存、静态表，再过滤 Codex 独占型号。Codex 只返回支持表或空列表；管理端 `AccountModels::from_catalog` 则取实际账号目录与支持表的交集。

## Kiro 链路与排障

- 请求由 `src/anthropic/converter/` 转为 Kiro 协议，`src/kiro/provider/` 通过 `MultiTokenManager` 选号、刷新和发送。管理端测试连接与推理必须共用 `main.rs` 创建的 `Arc<KiroProvider>`，否则并发信号量和端点限流桶会分裂。登录授权在 `src/admin/kiro_login/`，后续刷新归 `token_manager/`。
- 调度看 `token_manager/manager/core.rs` 与 `provider/retry.rs`。`priority` 默认优先当前可用账号，`balanced` 轮询。空白名单代表全池，绑定候选耗尽不能传空列表重试。刷新 429 在同轮选号内排除该账号，不增加刷新失败次数；端点级 429 只封对应账号和端点 30 秒，账号级 429 不封端点。发送失败会优先避开该账号。
- 区分三个时限：Kiro 上游 HTTP 总超时 1,000 秒；`upstreamReadTimeoutSecs` 默认 300 秒，设 0 仅关闭读空闲超时，重启生效；`/cc/v1/messages` 的 Kiro 流另有 300 秒全局截止时间，普通 `/v1/messages` 没有这层限制。
- 响应由 `src/kiro/parser/` 校验并解码 AWS Event Stream，再由 `src/anthropic/stream/` 重建 SSE，非流式聚合在 `handlers/nonstream.rs`。工具参数要在拼接完成后校验；非法 JSON 非流式返回 502，已开始的流发送错误事件。
- 模型变更同时核对 `src/openai/model_map.rs` 与 `src/anthropic/converter/model.rs`。新增 Kiro 型号还需检查静态目录、`fields.rs` 输出上限、`thinking.rs` 字段支持、`src/cache/breakpoint.rs` 缓存阈值和定价。Codex 型号核对 `src/codex/models.rs` 的支持表及独占规则；`src/admin/model_pricing.rs` 的 Codex 定价也用于 `src/model/usage/pricing.rs` 的费用估算。
- 思考控制不能叠加：`enabled` 走 `history[0]` 文本标签；支持原生字段的 Claude `adaptive` 走 `reasoningContentEvent`，Claude 4.5 回退文本协议。账号级 `thinkingAdaptive` 按实际选号裁决。Claude 和 GPT 分别使用 `output_config.effort`、`reasoning.effort`，不能把 `gpt-5.6-luna` 的特殊处理套给全部 GPT。

## 会话、缓存与用量

- 保持 `history[0]`、工具定义和 `agentContinuationId` 跨轮稳定。Kiro 会话优先取请求体标识（Claude Code 的 `metadata.user_id`；OpenAI 的 `prompt_cache_key` 优先于 `user`），其次 `X-Session-Id`、`X-Conversation-Id`，最后按系统提示、工具名与首条消息派生。缓存未命中先查 `drift_diag.rs` 的 `[exp2] history[0] first` 和 `prefix_diag.rs` 的 `[prefix-drift]`。
- `src/cache/mod.rs::select_final_usage` 依次使用上游计量、前缀估算、账号指纹、比例模拟。开启 `promptCacheAccounting` 后按 Key 和映射后的模型隔离断点，先计划、成功后提交。模拟用量不代表真实成本，核对 Kiro 消耗看 credits。
- `src/model/client_token_scale.rs` 控制 Kiro 客户端输入与缓存上报，不改变输出、模型窗口或代理计费。启动优先级为 `CLIENT_TOKEN_SCALE`、`CLIENT_TOKEN_PASSTHROUGH`、`clientTokenScale`、旧 `clientTokenPassthrough`；默认比例 1，旧 `false` 对应 0.6657。
- 按模型统计时不能从模型名推断账号池。`src/model/usage/daily.rs` 单列 `kiroCredits`；Codex 本地用量按 `CodexIdentity`（编号和创建时间）及北京时间聚合，官方用量按 UTC。管理端官方「今日」从 7 天数据中过滤 UTC 当天。

## 管理端生图

- 生图走 `/api/admin/image-studio/`，不经客户端推理分流。`src/admin/router.rs` 先校验管理密码，再检查开关与存储，之后提取请求。关闭 Codex 返回 403；存储未就绪返回 503；开启脱敏时禁止新生成，已有模板和历史仍可管理。出队和上游重发前复查开关。
- `src/image_studio/service.rs` 先保存排队任务，再异步执行。`src/codex/image_gen.rs` 区分文本驱动与图像工具模型；只有明确拒绝当前驱动的 400 才换驱动。从 SSE 提取并去重，校验图片后记 Codex 账号成功，不扣客户端 Key 额度。
- `src/image_studio/store.rs` 启动时先校验索引，再恢复中断任务和清理孤儿图片。`jobs.json` 存元数据及可选的 `pendingDeletes`，不存参考图原文。删除先持久化待删记录再移除文件，失败可按原 ID 或重启重试。排查历史缺失先核对配置目录、索引、计数器与 `assets/`，不要用空索引覆盖旧文件。
- 管理端 `src/components/image-studio/image-studio-page.tsx` 协调草稿、提交、轮询与历史分页。收藏只更新 `favorite`，不要用旧模板全量覆盖；重跑不得发送隐藏参考图。`src/api/image-studio.ts` 只在有使用者时共享鉴权图片，释放最后一个引用时取消下载或撤销 Blob URL。

## 仓库约束

- 修改前端先读 `DESIGN.md`。使用共享组件和主题令牌，管理端同步 `src/i18n/locales/zh.json` 与 `en.json`，用户端直接使用中文。核对窄屏与至少 1024px 的桌面布局。
- 遵循 `openspec/project.md` 的开发约定和 `openspec/specs/` 下的能力规范。优先使用现有 crate；大型 Rust 模块测试放所属模块的 `tests/`。修改环境变量或进程级开关的测试沿用 `KIRO_CONFIG_ENV_TEST_CHILD` 或生图 `run_in_child`，避免污染并行用例。
- 新配置同步 `config.example.json`。变更模型、配置或端点时核对 `README.md`、`README.en.md`、`docs/使用指南.md` 和 `web-ui/admin-ui/src/components/docs/`。旧文档的路径及选池说明与实现冲突时以当前源码和测试为准。
- 提交使用中文 Conventional Commits。打 `vX.Y.Z` 标签前先提交 `chore: 发布 vX.Y.Z`，同步 `Cargo.toml`、`Cargo.lock`（运行 `cargo check` 刷新）和 `src/admin/changelog_data.rs`。`.github/workflows/build.yaml` 会校验版本，并用 `scripts/extract_release_notes.py` 提取发布说明。
- 根目录 `AGENTS.md` 是本文件的本地镜像，已被 Git 忽略。修改后手动同步，用 `cmp CLAUDE.md AGENTS.md` 核对逐字节一致。
