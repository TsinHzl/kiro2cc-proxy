## 上下文

管理端（React 18 + TanStack Query 5 + Tailwind，非 react-router）通过 `web-ui/admin-ui/src/components/dashboard.tsx` 内的 `activeTab` state 分发页面（`useState` 联合类型在 `dashboard.tsx:68` 声明，同时 `src/components/dashboard/use-balance-fetcher.ts:8` 有独立的 `type DashboardTab` 联合类型，`dashboard.tsx:183` 把 `activeTab` 传给 `useBalanceFetcher`），侧边栏菜单在 `dashboard.tsx:864` 的 `navGroups` 数组中声明。主内容区分发链（`dashboard.tsx:933-1143`）中 `'apikeys'` 之后依次判断 `dailyView === 'list'`、`detailKeyId` 等，末尾兜底是账号管理面板（含 `failureLogCredentialId` / `throttleLogCredentialId` / `detailCredentialId` 日志详情分支）。

`codexEnabled` 运行时状态由 `src/codex/mod.rs` 的全局 `AtomicBool` 维护，通过 `GET/PUT /api/admin/config/codex-enabled` 暴露，前端由 `useCodexEnabled()`（queryKey `['codexEnabled']`）订阅。

Codex 账号池封装在 `src/codex/service.rs` 的 `CodexService`：
- 公开字段 `store: AccountStore`（`pick(exclude, allowed)`、`record_success`、`record_error`），公开方法 `refresh_account(id, force)`、`send`（固定走 `prepare_body`）。
- 私有字段 `responses_url`（`https://chatgpt.com/backend-api/codex/responses`）、`http`（client 级超时 1000s）；私有方法 `send_via(&account, body, session_id)`（`service.rs:159`）已实现：请求头注入、`401` 首次自动强制刷新令牌并原账号重试一次（**注意：若刷新失败在第 201 行直接返回 `Rejected { status: 401 }`，未把账号标 `Unauthorized` 也未 `record_error`**）、`429` 写 `cooldown_until` 和 `rate_limit_hits`、其他非 2xx 写 `record_error`（HTTP 状态码 400 也会走第 225 行 `record_error`）、成功响应 `x-codex-*` 额度头落账。**结论：`send_via` 返回 `Rejected` 时除「401 强制刷新失败」外均已在内部落账过，外层不得重复 `record_error`。**
- reqwest 的 `.timeout(1000s)` 只约束单次请求到响应头的建立，SSE `bytes_stream()` 后续读取不受其约束——所以必须在任务外层用 `tokio::time::timeout` 限制总时长。
- 上游模型不支持时返回的是 **HTTP 400 JSON**（`error.message` 形如 `The 'gpt-5.6-luna' model is not supported when using Codex with a ChatGPT account`），参考仓库 `codex2api` 用正则 `(?i)the '([^']+)' model is not supported` 从 `error.message` / `detail` / `message` 提取被拒模型（`handler.go:9028-9051`），并在**同一账号**上原地换驱动模型重试（`images.go:1743-1745`、`1787-1794`），驱动候选序列为 `["gpt-5.5", "gpt-5.6-terra", "gpt-5.6-sol", "gpt-6-astra"]`（外加默认 `gpt-5.6-luna`）。
- 上游 Codex `/responses` 的 `image_generation` 工具：外层 `model` 为文本驱动模型，工具 `tools[0]` 携带 `{ type: "image_generation", action: "generate"|"edit", model: "<去后缀基础模型>", size?, quality?, background?, output_format }`；参考图放 `input[0].content` 的 `input_image`（`image_url` 为 data URL）；图片结果在 `response.output_item.done`（`item.result`）与 `response.completed`（`response.output[].result`）中。
- 本仓库无数据库、无 `image` crate（禁止新增 crate）、`tower` 非直接依赖（测试用 `axum::serve` + `reqwest` 或直接调 handler 函数）。`SseParser`（`src/openai/sse.rs`）已正确处理 `\n\n` / `\r\n\r\n` 及跨 chunk 分割与 `finish()` 残帧收尾，仅缓冲上限常量 `MAX_BUFFERED_BYTES = 8MB` 写死。

## 目标 / 非目标

**目标：**
- 侧边栏条件展示「生图」tab，提供「工作台 / 提示词管理 / 历史任务」三个子 tab（不含图库、不含 GitHub 来源），视觉贴近参考截图但全面使用本仓库设计令牌与共享组件。
- 后端异步任务执行生图，复用 Codex 账号池选号/刷新/冷却/记账；模板、任务元数据、图片文件持久化在 `--config` 父目录下，重启不丢、ID 不复用。
- `codexEnabled` 关闭时后端一律 403、隐私脱敏开启时创建生成一律 503、队列积压超 20 返回 429；中英文案对称，完整自动化测试与真实浏览器布局核对。

**非目标：**
- 不改对外客户端 API（不提供 `/v1/images/generations`），不改 `codex/models.rs::MODELS`，不改 `send_via` 函数体逻辑。
- 不做本地像素超分（无 `image` crate），不做 `n>1` 一次多张、不做 API Key 归属计费、不做 PNG→JPEG 失败静默换格式，不做图库列表接口与参考图库选择器。

## 决策

### 决策 1：后端模块与统一参数校验矩阵
新建 `src/image_studio/`（`mod.rs`、`model.rs`、`store.rs`、`service.rs`、`handler.rs`），在 `src/main.rs` 声明 `pub mod image_studio;`。

**`src/image_studio/model.rs` 纯函数与类型（camelCase JSON 输出，入参字段兼容 camelCase 与 snake_case alias）**：
- 常量：`PROMPT_MAX_CHARS = 8000`、`MAX_INPUT_IMAGES = 10`、`MAX_IMAGE_BYTES = 20 * 1024 * 1024`、`MAX_TEMPLATE_TAGS = 12`、`MAX_TAG_CHARS = 40`、`MAX_NAME_CHARS = 100`、`MAX_JOBS_RETAINED = 1000`、`MAX_INFLIGHT_JOBS = 20`、`CONCURRENCY_LIMIT = 2`、`DEFAULT_JOB_TIMEOUT_SECS = 600`。
- `PromptTemplate`：`{ id: u64, name, prompt, model, size, quality, outputFormat, background, style, tags: Vec<String>, favorite: bool, usageCount: u64, lastUsedAt: Option<i64>, createdAt: i64, updatedAt: i64 }`（时间统一 Unix 毫秒）。`TemplateUpsert`：`{ name?: String, prompt: String, model?: String, size?: String, quality?: String, outputFormat?: String, background?: String, style?: String, tags?: Vec<String>, favorite?: bool }`。
- `ImageJob`：`{ id: u64, status: "queued"|"running"|"succeeded"|"failed", prompt: String, mode: "generate"|"edit", params: JobParams, inputImageCount: usize, templateId: Option<u64>, errorMessage: String, warning: String, durationMs: u64, createdAt: i64, startedAt: Option<i64>, completedAt: Option<i64>, assets: Vec<ImageAsset> }`。`JobParams`：`{ prompt, model, size, quality, outputFormat, background, style }`（**不含参考图 base64**）。
- `ImageAsset`：`{ id: String /* UUID 字符串 */, jobId: u64, filename: String, mimeType: String, bytes: u64, width: u32, height: u32, model: String, requestedSize: String, actualSize: String, quality: String, outputFormat: String, revisedPrompt: String, createdAt: i64 }`（不暴露磁盘绝对路径）。

**统一校验/归一矩阵（`validate_and_normalize_job(req)`，返回归一后的 `JobParams` + 校验后的 `input_images` 列表）：**

| 字段 | 规则 | 非法处理 |
|---|---|---|
| `prompt` | trim 后计字符数（`chars().count()`）必须 1..=8000 | 否则 `400` |
| `model` | trim 后 `split_size_alias` 拆 `(base, tier)`；若 `!base.to_lowercase().starts_with("gpt-image-")` 则整体归一为 `"gpt-image-2"`（丢弃非法后缀）；合法时保留 `<base>` 或 `<base>-2k`/`<base>-4k` | 不报错，归一 |
| `size` | `""`/`"auto"` → `"auto"`。非 auto 时解析 `WxH`（两侧 trim 后正整数，`u32`）：若 `base` 以 `gpt-image-2` 为前缀（含工作台全部 6 个模型），还须 `w%16==0 && h%16==0 && w*h <= 8_294_400 && max(w,h) <= 3*min(w,h)`；非 `gpt-image-2` 前缀仅要求正整数 `WxH` | 不满足格式或对应约束返回 `400` |
| `quality` | `""`/`"auto"` → `"auto"`；枚举合法集 `{auto,low,medium,high,xhigh,max}`；当 `base` 不以 `gpt-image-2.5` 也不以 `gpt-image-2.6` 开头且值为 `xhigh`/`max` 时归一为 `high` | 非枚举值（如 `ultra`）返回 `400` |
| `outputFormat` | `""` → `"png"`；仅允许 `png`/`webp`/`jpeg`（统一小写） | 其他值 `400` |
| `background` | `""`/`"auto"` → `"auto"`；仅允许 `auto`/`opaque`/`transparent` | 其他值 `400` |
| `inputImages` | 数组 ≤ 10 张；每项为 `data:image/(png|jpeg|webp|gif);base64,<base64>`（前缀大小写兼容），base64 解码后 `1..=20MB` 且文件头魔数匹配声明 MIME（PNG `\x89PNG`、JPEG `\xFF\xD8\xFF`、GIF `GIF8`、WebP `RIFF....WEBP`） | 任一不满足返回 `400`；`inputImages` 为空/缺省 → `mode="generate"`、`tool.action="generate"`，非空 → `mode="edit"`、`tool.action="edit"` |

`TemplateUpsert` 校验复用同一套 `model/size/quality/outputFormat/background/tags` 归一规则（tags：trim、单 tag 截断 40 字、忽略大小写去重、最多 12 个；`name` trim 后为空则取 `prompt.trim().chars().take(24)` 拼接默认名，`name` 字符数 > 100 返回 `400`，`prompt` 空或 > 8000 返回 `400`）。模板保存的 `model` 与 `size` 同样允许 `auto` 尺寸。

**`build_upstream_body(driver_model: &str, job: &NormalizedJob, input_images: &[String]) -> Value`**（供 `src/codex/image_gen.rs` 直接调用，只组装一次信封）：
- `(base, tier) = split_size_alias(&job.params.model)`（`tier` 为 `'1k' | '2k' | '4k'`，无后缀为 `'1k'`）。
- `tool = { "type": "image_generation", "action": job.mode_action, "model": base, "output_format": fmt }`；`quality != "auto"` 时写 `quality`；`background != "auto"` 时写 `background`。
- `size`：若 `params.size != "auto"`，直接使用显式 `params.size`（**即使与 `model` 档位后缀不一致，也以显式 `size` 为准**）；若 `params.size == "auto"` 且 `base` 以 `gpt-image-2` 开头，按 `tier` + 提示词关键词方向（square 词：方图/方形/square/1:1/头像/图标/徽标/贴纸/表情包/logo/icon/avatar；portrait 词：竖版/竖屏/纵向/portrait/vertical/9:16/海报/poster/封面/cover；landscape 词：横版/横屏/横向/宽屏/landscape/horizontal/wide/16:9/壁纸/wallpaper/电影感/cinematic/banner；优先级 square > portrait > landscape，默认 square）写 `size`：1k `1024x1024`/`1536x864`/`864x1536`，2k `2048x2048`/`2560x1440`/`1440x2560`，4k `2880x2880`/`3840x2160`/`2160x3840`；非 `gpt-image-2` 前缀且 `auto` 不写 `size`。
- `content` = `[{ "type": "input_text", "text": append_style(prompt, style) }]` + `input_images` 各转 `{ "type": "input_image", "image_url": url }`（`append_style`：`style` trim 非空 → `format!("{}\n\nStyle guidance: {}", prompt.trim(), style.trim())`，否则 `prompt.trim()`，只拼一次）。
- 顶层：`{ "model": driver_model, "instructions": "", "stream": true, "store": false, "parallel_tool_calls": true, "reasoning": { "summary": "auto" }, "include": ["reasoning.encrypted_content"], "tool_choice": { "type": "image_generation" }, "tools": [tool], "input": [{ "type": "message", "role": "user", "content": content }] }`。

**`image_dimensions(bytes) -> (u32, u32)`**：手写 PNG（16..20, 20..24 BE u32）/ JPEG（扫 FF marker，跳过 C4/C8/CC 的 SOF0..15 段，读 SOF 段 height/width BE u16）/ WebP（`VP8X` 24..27 与 27..30 LE 24 位 +1；`VP8L` 与 `VP8 ` 最小解析）/ GIF（6..8, 8..10 LE u16）头解析，失败返回 `(0, 0)` 不影响存图。

### 决策 2：持久化存储 `store.rs`（ID 独立计数器文件 + 原子写 + 恢复清理）
- `ImageStudioStore` 字段：`dir: PathBuf`、`assets_dir: PathBuf`、`inner: parking_lot::Mutex<InnerState>`。所有方法均为同步方法（磁盘写很小、在互斥锁内 `std::fs` + `atomic_write` 完成后立即返回，绝不跨 `.await` 持锁；文件字节读取用 `tokio::fs` 在拿锁拿到校验后的路径后再异步读，或同步小文件直读——图片读取改用「锁内校验 UUID + 查 `assets_index` 拿到 `PathBuf` → 释放锁 → `tokio::fs::read(path).await`」模式，避免锁内 IO 大图）。写图片新文件用 `tokio::fs::write` 先落盘（路径为 `<assets_dir>/<uuid>.<ext>`），随后进入锁内更新 `jobs` 内存并 `atomic_write` `jobs.json`（若 `jobs.json` 写失败则回滚内存与删除刚写的图片文件并报错，杜绝孤儿记录）。`jobs.json` 只存元数据，写入毫秒级。
- **JSON 文件全部 camelCase**：`TemplatesFile { #[serde(rename_all = "camelCase")] ... }` 或 struct 级 `#[serde(rename_all = "camelCase")]`：`{ nextTemplateId: u64, templates: [...] }`、`JobsFile { nextJobId: u64, jobs: [...] }`（`PromptTemplate` / `ImageJob` / `ImageAsset` 自身也统一 `rename_all = "camelCase"`）。
- **独立 ID 计数器文件防损坏复用**：目录内另存 `templates.counter` 与 `jobs.counter`（纯数字文本，`atomic_write`）。发放新 ID 时：在锁内取 `next_id = max(in_memory_next, counter_file_value, max_existing_id + 1, 1)`，**先把 `next_id + 1` 原子写入 `.counter` 文件并更新 `InnerState.next_*`（若此步失败则不发放 ID、返回 500）**，再写实体 JSON。这样即使 `templates.json` / `jobs.json` 损坏被备份重建（`*.corrupt-<ts>` 后从空开始），计数器文件仍在，新 ID 严格大于历史已发 ID。`templates.json` / `jobs.json` 内的 `nextTemplateId`/`nextJobId` 作为辅助冗余一并维护。
- `InnerState { templates: HashMap<u64, PromptTemplate>, next_template_id: u64, jobs: HashMap<u64, ImageJob>, assets_index: HashMap<String, u64 /* job_id */>, next_job_id: u64 }`。
- `load(dir)`：
  1. 建 `dir` 与 `assets_dir`；读 `.counter` 与 JSON（不存在/空 → 默认；JSON 解析失败 → 复制/改名为 `<file>.corrupt-<ts>` 并 `tracing::error!` 后按空加载）。
  2. 初始化 `next_template_id` / `next_job_id` = `max(文件 next_id, 现存 max_id + 1, counter 值, 1)` 并回写 `.counter`。
  3. 把所有 `queued`/`running` 任务改为 `failed`、`errorMessage = "服务重启导致任务中断"`、`completedAt = now`；若有改动立即写 `jobs.json`。
  4. 遍历 `assets/` 目录所有常规文件：文件名 stem 不在当前所有任务 `assets` 的 `id` 集合中则删除（清理崩溃留下的孤儿图片；仅删除 stem 为合法 UUID 的文件，不动其它未知文件）。
- 模板 API：`list_templates()`（排序：`favorite` 降序 → `updatedAt` 降序 → `id` 降序）、`get_template(id)`、`create_template(upsert)`、`update_template(id, upsert)`（`updatedAt = now`）、`delete_template(id)`、`increment_template_usage(id)`（模板存在才 `usageCount += 1`、`lastUsedAt = Some(now)`，**不改 `updatedAt`**）。
- 任务 API：
  - `count_inflight(&self) -> usize`（状态为 `queued` 或 `running` 的任务数）。
  - `create_job(job)`：分配 ID、插入并立即持久化 `jobs.json`；持久化成功后执行保留淘汰（若总任务数 > 1000，按 `id` 升序找 `succeeded`/`failed` 任务直到总数 ≤ 1000，先更新并写 `jobs.json` 成功后再删这些任务磁盘图片文件与索引）。
  - `mark_running(id)`、`mark_succeeded(id, assets, duration_ms, warning)`、`mark_failed(id, msg, duration_ms)`：更新内存 → `atomic_write` `jobs.json`（失败时 `tracing::error!` 并返回 Err，由 service 记录，保持内存一致）。
  - `get_job(id)`、`list_jobs(status, q, model, page, page_size)`：筛选规则：
    - `status`：非空且非 `"all"` 时要求 `status` 字符串精确匹配（非法 status 值直接返回空集）。
    - `q`：trim、转小写，若去掉前导 `#` 后为纯数字则同时匹配 `job.id == n`，并匹配 `prompt`、`params.model`、`error_message`（内存字段 `errorMessage`）、`warning` 的小写包含。
    - `model`：非空且非 `"all"` 时匹配 `params.model == model`（忽略大小写）或 `split_size_alias(params.model).0 == model`（支持选基础模型筛出 `-2k`/`-4k` 任务）。
    - 过滤后按 `id` 降序排序，`total` 为过滤后长度；`page` 最小 1，`page_size` 钳制 `1..=100`；超出最大页返回空 `jobs` 且 `total` 不变。
  - `delete_job(id)`：锁内先查状态，`queued`/`running` → 返回 `StoreError::Conflict`（HTTP 409）；不存在 → `None`（404）；否则先从内存移除并 `atomic_write` `jobs.json`（写失败则恢复内存条目并报 500，不删文件），成功后再删除 `assets` 对应文件并清 `assets_index`。
  - `get_asset(asset_id)` / `asset_path_if_exists(asset_id)`：要求 `uuid::Uuid::parse_str(asset_id)` 合法且 `assets_index` 中存在，返回元数据/拼接的 `assets_dir.join(filename)`（`filename` 为服务端生成的 `<uuid>.<ext>`，无外部输入片段）。
  - `delete_asset(asset_id)`：UUID 与索引校验 → 在所属 job 的 `assets` 中移除该资产、同步移除 `assets_index` → `atomic_write` `jobs.json`（失败回滚内存）→ 成功后删除磁盘文件。删除单个资产**不改变** job 的 `status`（任务仍保留为历史记录，`assets` 变少；前端当某 job `assets` 为空且正在画布展示时回空态）。

### 决策 3：上游调用与调度（`src/codex/image_gen.rs`）
- 模块接入：
  - `src/codex/mod.rs`：加 `mod image_gen;` 与 `pub(crate) use image_gen::{ImageUpstreamError, ImageUpstreamOutcome, ImageUpstreamImage};`（参数类型放 `src/image_studio/model.rs` 的 `NormalizedJob`，`image_gen` 直接 `use crate::image_studio::model::{build_upstream_body, NormalizedJob}`）。
  - `src/codex/service.rs`：仅将 `send_via` 与 `REFRESH_BEFORE_REQUEST_SECS` 声明前的 `async fn` / `const` 改为 `pub(super) async fn` / `pub(super) const`（不改函数体）。
  - `src/codex/account.rs`：新增 `pub(crate) fn pick_prefer_paid(&self, exclude: &HashSet<u64>, preferred_only: bool) -> Option<CodexAccount>`：`preferred_only == true` 时只在 `a.schedulable(now) && !a.plan_type.eq_ignore_ascii_case("free")` 中选 `last_used_at` 最小者；`preferred_only == false` 时与原 `pick` 相同；选中同样更新 `last_used_at` 并标 `dirty`。原 `pick` 不动。
  - `src/openai/sse.rs`：给 `SseParser` 增加字段 `max_buffered_bytes: usize`（`Default` 与 `new()` 设为原常量 `MAX_BUFFERED_BYTES`），新增 `pub(crate) fn new_with_max_buffer(max_buffered_bytes: usize) -> Self`，`push` 中把 `MAX_BUFFERED_BYTES` 替换为 `self.max_buffered_bytes`（其余扫描、溢出丢弃逻辑、`finish()`、`parse_block` 完全不动——已处理跨 chunk CRLF 与残帧收尾）。同时 `src/openai/sse.rs` 的 `SseItem`/`SseParser` 已是 `pub(crate)`，可直接从 `src/codex/image_gen.rs` 调用 `crate::openai::sse::{SseItem, SseParser}`。
- `generate_image_upstream(&self, job: &NormalizedJob, input_images: &[String]) -> Result<ImageUpstreamOutcome, ImageUpstreamError>` 流程（调用方在外层包 `tokio::time::timeout`）：
  - 常量：`DRIVER_MODELS: [&str; 5] = ["gpt-5.6-luna", "gpt-5.5", "gpt-5.6-terra", "gpt-5.6-sol", "gpt-6-astra"];`（**全部属于本仓库 `MODELS` 13 项内**：`gpt-5.6-luna`、`gpt-5.5`、`gpt-5.6-terra`、`gpt-5.6-sol`、`gpt-6-astra` 均在其中）。
  - `rejected_drivers: HashSet<String>`（小写）记录本次任务所有已被点名拒绝的驱动；`tried_accounts: HashSet<u64>` 记录本次已尝试过的账号（**跨账号不重复选同一个号**，因此无需按驱动重置账号排除集）。
  - 外层循环 `for _ in 0..3`（最多 3 个不同账号）：
    1. 选号：`self.store.pick_prefer_paid(&tried_accounts, true)` 返回 `None` 时再 `self.store.pick_prefer_paid(&tried_accounts, false)`；两者都 `None` → `break`（无更多可调度账号）。把选中账号加入 `tried_accounts`。
    2. 到期先刷新：`account.expires_within(REFRESH_BEFORE_REQUEST_SECS) && !account.at_only()` 时先 `let _ = self.refresh_account(account.id, false).await`（失败也用现有 token 继续走 `send_via` 的 401 处理，与 `send` 一致；若返回新账号则更新局部 `account`）。
    3. 内层循环 `for driver in DRIVER_MODELS`（跳过 `rejected_drivers` 中已有的驱动）：
       - 构造 `body = build_upstream_body(driver, job, input_images)`，`session_id = uuid::Uuid::new_v4().to_string()`（同一任务一个 session_id 跨重试复用，放在循环外生成）。
       - 调 `self.send_via(&account, &body, &session_id).await`：
         - `Ok(response)`：调 `read_image_sse(response).await`（见下方 SSE 折叠器，遇到终态立即返回不等 EOF）：
           - 有图（≥1 张）：按 `response.tool_usage.image_gen`（若是对象且 input/output 任一非零）否则 `response.usage` 经 `super::upstream::TokenUsage::from_response_usage` 取 `input`/`output`（注：`upstream` 是 `mod upstream;` 兄弟私有模块，可在 `src/codex/mod.rs` 把 `mod upstream;` 改为 `pub(crate) mod upstream;` 或直接 `use super::upstream`——Rust 中同 crate 的子模块可以访问祖先模块的私有子模块！`src/codex/image_gen.rs` 作为 `codex` 的子模块，`super::upstream` 与 `super::service` 都可见，无需把 `upstream` 改成 `pub(crate)`，只需 `service.rs` 里 `send_via` 自身改为 `pub(super)` 即可），调 `self.store.record_success(account.id, input, output)`，返回 `Ok(ImageUpstreamOutcome { images, input_tokens: input, output_tokens: output, account_label: account.usage_label() })`（`usage_label` 是 `pub(super)`，同 crate 子模块可调）。
           - 无图/流内错误：仅此处（HTTP 200 流内失败，`send_via` 未落账）调一次 `self.store.record_error(account.id, &short_msg)`，**立即 `return Err(ImageUpstreamError::Upstream(short_msg))`**（不换驱动、不换号——内容审核拒绝/生成失败重试无意义）。
         - `Err(SendError::Rejected { status, body })`：
           - `status == 400`：用 `codex_unsupported_model_from_body(&body)`（内部用已引入的 `regex` crate 编译一次 `(?i)the '([^']+)' model is not supported`，按 `error.message` → `detail` → `message` → 原始 body 顺序匹配）提取被拒模型名：
             - 若提取出的模型名 `eq_ignore_ascii_case(driver)`：将 `driver` 加入 `rejected_drivers`，**`continue` 内层循环在同一 `account` 上换下一个未拒绝的 driver 重发**（`send_via` 内部已对 400 调过一次 `record_error`，外层不重复调）。
             - 否则（被拒的是 `gpt-image-*` 或正则未命中，例如提示词违规）：**`return Err(ImageUpstreamError::Upstream(readable_400_msg(&body)))`**（不换号不换驱动）。
           - `status == 401`（含首次 401 强制刷新失败提前返回的分支）：若 `!account.at_only()` 把账号 `state` 置为 `AccountState::Unauthorized`、`last_error = Some("上游返回 401，令牌无效")`（若刷新已成功重试过仍 401，`send_via` 已标过，重复置同值无副作用），并调一次 `self.store.record_error(account.id, "上游返回 401")` 计入失败次数；然后 `break` 内层循环（换下一账号）。
           - 其他 `401/403/429/5xx`（`send_via` 已落账冷却/额度/错误）：不重复 `record_error`，`break` 内层循环换下一账号（用 `last_rejected = Some(body)` 暂存错误摘要供最终全败时返回）。
         - `Err(SendError::Transport(msg))`（`send_via` 已 `record_error`）：`break` 内层循环换下一账号。
         - `Err(SendError::NoAccount)`：不会出现（未走 `send`），兜底 `break`。
  - 所有账号/驱动均失败后的兜底：若 `rejected_drivers` 已覆盖全部 `DRIVER_MODELS`（说明驱动模型整体被上游下线）返回「文本驱动模型均不被当前 Codex 账号支持」；否则返回最后一次 `last_rejected` 提取的简洁错误（截断 300 字、不含 URL），或 `NoAccount`（「没有可调度的 Codex 账号，请检查账号启用状态与额度冷却」）。
  - **最坏耗时上界**：外层被 `ImageStudioService` 的 `tokio::time::timeout(job_timeout)` 包裹，3 账号 × 5 驱动理论最多 15 次 `send_via`（每次遇驱动 400 立即返回很快），一旦总耗时超过 `job_timeout`（默认 600s）立即取消 future 并判超时失败，不会无限挂起。

**SSE 折叠与读取（`read_image_sse`）**：
- 用 `SseParser::new_with_max_buffer(32 * 1024 * 1024)` + `response.bytes_stream()`（`futures::StreamExt` 已在依赖中）。
- 状态：`by_index: BTreeMap<i64, Value>` 存 `response.output_item.done` 的 `item`（key 为 `output_index` 或兜底序号）；`completed_response: Option<Value>`；`text_acc: String`（收集 `response.output_text.delta` 的 `delta` 字段，最多累积 600 字符用于错误预览）；`last_error: Option<String>`。
- 逐事件 `data["type"]`（或 `SseItem::Event.name` 回退）分发：
  - `response.output_item.done`：插入 `by_index`。
  - `response.output_text.delta`：追加文本（上限 600 字符）。
  - `response.completed`：取 `data["response"]`，立即生成 `Completed` 结果并 **return（结束读取，不等后续 chunk）**。
  - `response.incomplete`：立即返回 `Err`（附 `incomplete_details.reason` 或文本预览）。
  - `response.failed`：立即用 `super::sse::failure_message(&data["response"]["error"])` 返回 `Err`。
  - `error`：立即用 `super::sse::failure_message(&data)` 返回 `Err`。
  - `SseItem::Done`（`[DONE]`）：立即结束循环（若尚未收 `completed`，用已收集 `by_index` 兜底判断是否有图）。
- 流 EOF：调 `parser.finish()` 把残余事件喂入同一处理逻辑（若其中有终态则按上面立即返回），之后若仍无 `completed` 但有图片则兜底成功，否则返回「上游响应在完成前中断」。
- 提取图片：优先把 `by_index` 按 key 升序取出所有 `item["type"] == "image_generation_call"` 且 `item["result"]` 为非空字符串的项，再用 `completed.response["output"]` 中满足条件的项按 `item["id"]`（非空时）或结果 base64 哈希/内容相等补充去重合并（若 `by_index` 已有同 id 项则跳过，若 `by_index` 为空而 `completed` 有则全部收进来）；每项记录 `b64`（`result` 字符串，若带 `data:` 前缀在使用处剥掉）、`revised_prompt`、`output_format`、`reported_model`。无图时错误文本取 `output` 中 `type == "message"` 的 `output_text` 或 `text_acc`，截断 600 字，为空则写 `"上游未返回图片"`。

### 决策 4：`ImageStudioService`（`service.rs`）与超时注入
- 结构：
  ```rust
  pub struct ImageStudioService {
      pub store: ImageStudioStore,
      codex: Arc<CodexService>,
      semaphore: Arc<tokio::sync::Semaphore>, // 2 许可
      job_timeout: Duration,                 // 默认 600s，测试可注入 50ms
  }
  ```
- `load(dir: PathBuf, codex: Arc<CodexService>) -> anyhow::Result<Arc<Self>>`（用默认 600s 与并发 2）；`pub(crate) fn with_limits(store, codex, job_timeout, concurrency)`（`pub(crate)` 供本模块与集成测试注入短超时与并发上限）。
- `submit(&self, req: CreateJobRequest) -> Result<ImageJob, StudioServiceError>`：
  1. `model::validate_and_normalize_job(&req)?`（失败返回 400）。
  2. `if self.store.count_inflight() >= MAX_INFLIGHT_JOBS { return Err(StudioServiceError::QueueFull); }`（映射 HTTP 429，防排队任务持 base64 参考图撑爆内存）。`count_inflight` 检查与 `create_job` 之间可能有极短并发竞态 → 把 `inflight` 计数放在 store 锁内用 `create_job_if_below_limit(limit, job)` 原子检查 + 插入，确保并发提交也不会突破 20 个在途上限。
  3. 构造 `ImageJob`（`status = Queued`、`mode` 按 `input_images` 是否为空、`params` 已归一、`inputImageCount` 记录张数、`createdAt = now`），调 `store.create_job_if_below_limit(MAX_INFLIGHT_JOBS, job)`；若携带 `template_id` 则 `store.increment_template_usage(template_id)`（模板存在才加）。
  4. `let svc = Arc::clone(self);`（`submit(&self: &Arc<Self>, ...)` 接收 `self: &Arc<Self>` 以便 clone Arc 进 `tokio::spawn`），`let imgs = input_images;`（**仅内存 move，绝不落盘**）。
     `tokio::spawn(async move { svc.run_job(job.id, job.params.clone(), imgs).await; });`
  5. 返回创建时的 `ImageJob`（状态 `queued`）。
- `run_job`：
  1. `let Ok(_permit) = Arc::clone(&self.semaphore).acquire_owned().await else { return };`（服务关闭拿不到许可直接返回，下次启动恢复为 failed）。
  2. `store.mark_running(id)`（返回 `startedAt`，记入 `start_instant = Instant::now()`）。
  3. `let upstream_fut = self.codex.generate_image_upstream(&normalized, &imgs);`
     `match tokio::time::timeout(self.job_timeout, upstream_fut).await`：
     - `Err(_elapsed)` → `store.mark_failed(id, format!("生成超时（超过 {} 秒）", self.job_timeout.as_secs()), duration_ms)`。
     - `Ok(Err(e))` → `store.mark_failed(id, e.user_message(), duration_ms)`。
     - `Ok(Ok(outcome))` → 对 `outcome.images` 中每一项：base64 解码（容忍 `data:...;base64,` 前缀）→ 用魔数识别真实图片格式与 MIME（识别不出则按 `item.output_format` 映射，再不行 `png`）→ 生成 `asset_uuid = Uuid::new_v4().to_string()`，文件名为 `<asset_uuid>.<ext>`，**先 `tokio::fs::write` 落盘**，成功后再收集为待登记 `ImageAsset`；循环结束后若至少 1 张写入成功：先在 store 锁内一次性更新 job 的 `assets` 并 `mark_succeeded`（把成功写盘的 assets 写入 `jobs.json`，若 JSON 写失败则把刚写的文件删掉并 `mark_failed`），失败的个别张原因拼进 `warning`；若 0 张成功 → `mark_failed("上游图片解码或保存失败")`。这样磁盘文件写入与 JSON 索引更新之间若进程崩溃，残留文件也会被下次启动的孤儿清理删掉，不会长期泄漏。

### 决策 5：管理端 API、门控顺序与启动装配
路由挂 `/api/admin/image-studio`（`src/admin/router.rs` 新建 `image_studio_routes` Router，`.layer(DefaultBodyLimit::max(48 * 1024 * 1024))` + `.layer(middleware::from_fn_with_state(state.clone(), admin_auth_middleware))`）：

| 方法 | 路径（前缀 `/api/admin/image-studio`） | 请求 | 响应 |
|---|---|---|---|
| `GET` | `/templates` | Query `q?`（可选） | `200 { "templates": [...] }` |
| `POST` | `/templates` | `TemplateUpsert` | `200 { "template": {...} }` / 400 |
| `PUT` | `/templates/{id}` | `TemplateUpsert`（全量；前端收藏/编辑都传全量字段） | `200 { "template": {...} }` / 404 |
| `DELETE` | `/templates/{id}` | — | `200 { "success": true, "message": "已删除" }` / 404 |
| `POST` | `/jobs` | `{ prompt, model?, size?, quality?, outputFormat?, background?, style?, templateId?, inputImages?: string[] }`（全部 camelCase + snake_case alias） | `200 { "job": ImageJob }`（400 / 403 / 429 队列满 / 503） |
| `GET` | `/jobs` | Query `page`、`pageSize`（alias `page_size`）、`status`、`q`、`model` | `200 { "jobs": [...], "total": N, "page": p, "pageSize": s }`（先筛选后分页） |
| `GET` | `/jobs/{id}` | — | `200 { "job": ImageJob }` / 404 |
| `DELETE` | `/jobs/{id}` | — | `200 { "success": true, "message": "已删除" }` / 404 / 409 |
| `GET` | `/assets/{assetId}/file` | Query `download`（`"1"` 为下载附件） | `200` 图片二进制，`Content-Type` 为 asset.mimeType，`Content-Disposition: inline\|attachment; filename="<ascii_safe_name>"`，`Cache-Control: private, max-age=3600`，`X-Content-Type-Options: nosniff` |
| `DELETE` | `/assets/{assetId}` | — | `200 { "success": true, "message": "已删除" }` / 404 |

**门控纯函数与唯一判定顺序**（所有 handler 第一行调用 `guard(state, is_generate)?`，`is_generate` 仅 `POST /jobs` 为 `true`）：
```rust
pub(crate) fn guard_decision(codex_enabled: bool, store_ready: bool, redact_active: bool, is_generate: bool) -> Result<(), (StatusCode, &'static str)> {
    if !codex_enabled {
        return Err((StatusCode::FORBIDDEN, "Codex 代理未开启，请先在设置页开启 Codex 代理"));
    }
    if !store_ready {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "生图工作台存储未初始化"));
    }
    if is_generate && redact_active {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "隐私脱敏开启时不支持 Codex 生图直连，请先关闭脱敏开关"));
    }
    Ok(())
}
```
handler 传入 `crate::codex::enabled()`、`state.image_studio.is_some()`、`crate::redact::Scope::current().any()`，**`codex_enabled` 永远最先判断**（即使 `state.image_studio == None` 也返回 403 而不是 503）。单测只测纯函数 `guard_decision` 的全部真值组合（含 `codex_enabled=false, store_ready=false → 403`），不修改全局 `AtomicBool`。中间件 `admin_auth_middleware` 在外层先执行，未带管理密码一律 401。

**`AdminState` 与启动装配**：
- `src/admin/middleware.rs`：`pub image_studio: Option<Arc<crate::image_studio::ImageStudioService>>`（`AdminState::new` 设 `None`）+ `with_image_studio(mut self, svc: Arc<...>) -> Self`；用 `cargo check --all-targets` 搜索 `AdminState {` 字面量构造点补 `image_studio: None`。
- `src/main.rs`（在 `chat_session_store` 初始化之后、`throttle_data_dir` 与 `codex_service` 均在作用域的位置）：`ImageStudioService::load(throttle_data_dir.join("image_studio"), codex_service.clone())` 成功 `with_image_studio`，失败记 `tracing::error!` 不影响启动。

### 决策 6：前端架构、`dashboard.tsx` 精确接入与纯函数测试拆分

**新文件**：
- `src/types/image-studio.ts`：`PromptTemplate`、`ImageAsset`、`ImageJob`、`JobParams`、`TemplateUpsert`、`CreateJobRequest`（字段与后端 camelCase 完全一致，`inputImages?: string[]`）、`ImageJobStatus`。
- `src/api/image-studio.ts`：从 `@/api/credentials` 导入 `api` 实例（自带 `x-api-key`）封装模板 CRUD、任务创建/列表/详情/删除、单资产删除；`fetchAssetBlob(assetId: string): Promise<Blob>` 用 `fetch('/api/admin/image-studio/assets/' + encodeURIComponent(assetId) + '/file', { headers: { 'x-api-key': storage.getApiKey() ?? '' } })`（非 2xx 解析 `error.message` 抛 Error）；`downloadAsset(asset)` = `fetchAssetBlob` + `saveBlob`（复用 `@/lib/download` 的 `saveBlob`）；`copyTextToClipboard(text): Promise<boolean>`（优先 `navigator.clipboard?.writeText`，失败/不存在则用离屏 `<textarea>` + `document.execCommand('copy')` 兜底，兼容 HTTP 非安全上下文）；`copyImageToClipboard(blob): Promise<'ok' | 'unsupported'>`（仅当 `navigator.clipboard?.write` 与 `window.ClipboardItem` 存在且 `window.isSecureContext` 时执行，非 PNG 用 canvas 转 PNG，否则返回 `'unsupported'` 由调用方 toast 提示用下载）。
- `src/components/image-studio/image-studio-models.ts`（纯 TS 常量与函数，不依赖 React/DOM，供 `node --test` 直接 import）：
  - `IMAGE_BASE_MODELS = ['gpt-image-2', 'gpt-image-2.5-flare', 'gpt-image-2.5-sunburst', 'gpt-image-2.6', 'gpt-image-2.6-flare', 'gpt-image-2.6-sunburst'] as const`
  - `IMAGE_SIZE_TIERS = ['1k', '2k', '4k']`，`ASPECT_RATIO_IDS = ['auto', '1:1', '16:9', '9:16']`
  - `IMAGE_STYLE_PRESETS`：8 项 `{ id, labelKey: 'imageGen.styles.<id>', value: '<英文风格串>' }`（value 字符串原样沿用 `codex2api` 实测值，图标映射在组件侧写 lucide 组件）
  - `splitImageModel(model): { base: string, tier: '1k'|'2k'|'4k' }`、`composeImageModel(base, tier): string`（`1k` 无后缀，其余加 `-2k`/`-4k`）
  - `sizeForAspect(tier, ratio): string`（`auto` → `'auto'`，其余查 12 格映射表）、`aspectForSize(tier, size): AspectRatioId | null`（`size === 'auto'` → `'auto'`，在映射表中 → 对应比例，查不到 → `null` 表示自定义尺寸保留原值）
  - `supportsHighTierQuality(baseModel)`（`gpt-image-2.5` / `gpt-image-2.6` 前缀）、`qualityOptionsForModel(baseModel)`、`normalizeQualityForModel(model, quality)`（切模型时 `xhigh/max` → `high`）
  - `buildJobsQuery({ page, pageSize, status, q, model })`：返回 `Record<string, string>`（仅包含非空非默认项，`status !== 'all'` 才带 `status`，`q.trim()` 非空才带 `q`，`model !== 'all'` 才带 `model`，始终带 `page` 与 `pageSize`）
  - `formatBytes`、`formatDuration`、`formatRelativeTime` 等纯格式化函数。
- `src/components/image-studio/image-studio-templates.ts`（纯 TS 函数）：
  - `selectTemplates(templates, { query, tag, favoriteOnly, sort })`：NFKC + trim + lower 归一 `query`，匹配 `name`/`prompt`/`style`/`tags`；`tag` 非空时要求 `tags` 包含该 tag；`favoriteOnly` 过滤；排序 `updated`（`updatedAt` 降序，平级 `id` 降序）、`used`（`usageCount` 降序，再 `updatedAt` 降序）、`name`（`localeCompare`）。
  - `pickQuickTemplates(templates, query, limit = 12)`：按 `favorite` 优先再 `usageCount` 降序，过滤 `query` 后取前 12 条。
  - `parseTemplateTags(input: string): string[]`（按中英文逗号/空格拆分、trim、小写去重保留首次原样、单 tag 截 40 字、最多 12 个）。
  - `STARTER_IDS`（8 个 id 与默认 `size`/`styleId` 常量）+ `starterToTemplateUpsert(id, texts: { prompt: string, styleValue: string, tagLabels: string[] })`：返回 `TemplateUpsert`（`model: 'gpt-image-2.6'` 或 `starter.model`、`size: starter.size`、`quality: 'auto'`、`outputFormat: 'png'`、`background: 'auto'`、`style: styleValue`、`tags: tagLabels`）。文案从 `t('imageGen.starters.<id>.prompt')` 取，纯函数通过参数传入以保证可测。
- `src/components/dashboard/dashboard-nav.ts`（纯 TS，把 `Dashboard` 的菜单组装逻辑抽出来，便于单测而不需要渲染整个 `Dashboard`）：
  - `export type DashboardTab = 'credentials' | 'apikeys' | 'daily' | 'settings' | 'logs' | 'models' | 'chat' | 'changelog' | 'theme' | 'docs' | 'prompts' | 'imagegen'` —— **同时修改 `src/components/dashboard/use-balance-fetcher.ts` 第 8 行的 `type DashboardTab` 改为 `import type { DashboardTab } from './dashboard-nav'`（删掉本地重复联合类型定义）**，`dashboard.tsx` 的 `useState<DashboardTab>('credentials')` 也从 `./dashboard/dashboard-nav` 导入，消灭两处类型漂移！（检查 `useBalanceFetcher` 内部对 `activeTab` 的比较：`dashboard.tsx:177` 调用处直接传 `activeTab`，`useBalanceFetcher` 内部只在 `activeTab !== 'credentials'` 或类似条件做跳过时需查看实现确认 `imagegen` 是否安全——实施时读 `use-balance-fetcher.ts` 全部 60 行确认 `imagegen` 不会触发多余余额请求，若会触发则在传参处传 `activeTab === 'imagegen' ? 'logs' : activeTab` 并在注释说明）。
  - `buildMainNavItems({ codexEnabled, activeTab, labels, icons, onSelect })`：返回 `navGroups[0].items` 数组，`codexEnabled` 为 true 时在 `chat` 后追加 `{ key: 'imagegen', label: labels.imageGen, icon: icons.image, count: undefined, active: activeTab === 'imagegen', onClick: () => onSelect('imagegen') }`；`codexEnabled` 为 false 时不含该项。
  - `resolveDashboardTabAfterCodexToggle(activeTab: string, codexOn: boolean): DashboardTab`：返回 `!codexOn && activeTab === 'imagegen' ? 'credentials' : activeTab`。

**`dashboard.tsx` 集成精确规则**：
1. `activeTab` 类型改为 `useState<DashboardTab>('credentials')`（`DashboardTab` 来自 `./dashboard/dashboard-nav`），`use-balance-fetcher.ts` 同步改用同一类型（含 `'imagegen'`，编译期由 `tsc -b` 保证不漏）。
2. `navGroups[0].items` 使用 `buildMainNavItems` 或按同结构 `...(codexOn ? [{ ... }] : [])` 插入在 `chat` 之后。
3. 「生图」菜单 `onClick`（以及点击其它 tab 时的通用清理逻辑保持一致）：`setActiveTab('imagegen'); setDetailKeyId(null); setDetailCredentialId(null); setDailyView(null); setFailureLogCredentialId(null); setThrottleLogCredentialId(null)`（**5 个状态全部清空**）。
4. 新增 `useEffect(() => { if (!codexOn && activeTab === 'imagegen') { setActiveTab('credentials'); setFailureLogCredentialId(null); setThrottleLogCredentialId(null); setDetailCredentialId(null); setDetailKeyId(null); setDailyView(null) } }, [codexOn, activeTab])`。
5. 三元渲染链插入位置：紧跟在 `activeTab === 'apikeys' ? (...)` 分支闭合之后、`dailyView === 'list'` 判断之前，写 `activeTab === 'imagegen' && codexOn ? (<ImageStudioPage />) : dailyView === 'list' ? ...`（这样当 `codexOn` 为 true 时绝不会落入后面的 `failureLogCredentialId` / `dailyView` / 账号面板分支；当 `codexOn` 变 false 的瞬间虽先渲染兜底分支但 5 个详情 state 均已是 null（进入时已清）且下一帧 `useEffect` 立即切回 `credentials`）。
6. 检查 `dashboard.tsx` 中所有引用 `activeTab` 的条件（如 `useBalanceFetcher` 参数、`providerTabs`、自动刷新 hooks）：若 `useBalanceFetcher` 内 `activeTab === 'credentials'` 才自动拉取余额，则 `imagegen` 自动不拉（无副作用）；若其判断是 `activeTab !== 'credentials'` 之类，需阅读代码确认行为无害。

**页面与组件**（目录 `src/components/image-studio/`）：
- `image-studio-page.tsx`：
  - 用 `<PageHead crumb={[t('dashboard.navMain'), t('imageGen.title')]} title={t('imageGen.title')} note={t('imageGen.subtitle')} actions={<Segmented ... 3 子 tab ... />} />`（**必传 `crumb`**）。
  - 3 个子 tab：`pageTab: 'studio' | 'prompts' | 'history'`（默认 `'studio'`），页面组件在子 tab 切换时不卸载，`useState` 草稿全部保留。
  - 草稿真源：`prompt`、`model`（完整模型别名如 `gpt-image-2-2k`）、`size`（`'auto'` 或 `'WxH'`）、`quality`、`outputFormat`、`background`、`style`、`inputImages: string[]`、`selectedTemplateId: number | null`。派生：`baseModel/tier = splitImageModel(model)`、`ratio = aspectForSize(tier, size)`（为 `null` 时 4 个比例按钮均不高亮、保留 `size` 原值）；切档位 `changeTier(nextTier)` → `setModel(composeImageModel(baseModel, nextTier))` + `setSize(sizeForAspect(nextTier, aspectForSize(tier, size) ?? 'auto'))`（保留比例到新档位像素）；切比例 `changeRatio(nextRatio)` → `setSize(sizeForAspect(tier, nextRatio))`（`auto` 时 `size = 'auto'`）；切基础模型 `changeBaseModel(nextBase)` → `setModel(composeImageModel(nextBase, tier))` 并 `setQuality(q => normalizeQualityForModel(nextBase, q))`。
  - 数据加载与轮询：
    - 挂载时 `loadTemplates()`（`GET /templates`）与 `loadRecentJobs()`（`GET /jobs?page=1&pageSize=12`），失败 `toast.error(extractErrorMessage(e))`。
    - 当 `recentJobs` 或 `currentJob` 或 `historyJobs` 中存在 `queued/running` 时启动 4s 轮询（用 `useEffect` + `setInterval` 清理）：回调内检查 `document.visibilityState === 'visible'` 与 `inFlightRef.current === false` → 置 `inFlightRef.current = true` → 拉 `GET /jobs?page=1&pageSize=12` 更新 `recentJobs`；若 `currentJob` 存在则优先用列表里同 id 项更新，若列表中无此 id（非前 12 条）单独 `GET /jobs/{id}` 更新；若当前 `pageTab === 'history'` 同步重新拉当前页 `loadHistoryJobs(historyQuery)`；结束后若有任务从进行中变为终态再 `loadTemplates()`（防止模板计数/外部变更滞后）。全部清理在 effect cleanup。
  - 跨组件动作编排（写死在页面容器，子组件只回调 props）：
    - `handleSubmit(overrideParams?)`：提交前前端校验 `prompt.trim()` 非空且字符数 ≤ 8000；若 `mode === 'edit'`（用户手动选了图生图）则要求 `inputImages.length > 0`；组装 `CreateJobRequest`（`inputImages` 非空才带）→ `POST /jobs` → 新 `job` 设 `setCurrentJob(job)`、`setPageTab('studio')`、立即插入 `recentJobs` 头部、`loadRecentJobs()`（带 `templateId` 提交后也 `loadTemplates()` 刷新 `usageCount`）。请求期间只 disable 按钮防重复点击（提交接口立即返回），失败 `toast.error`。
    - `applyTemplate(t)`：设 `prompt/model/size/quality/outputFormat/background/style`、`setSelectedTemplateId(t.id)`、`setPageTab('studio')`（不覆盖 `inputImages`）。
    - `continueEditFromAsset(asset)`：`fetchAssetBlob(asset.id)` → `FileReader` 转 data URL（或 Blob → base64 拼 `data:${asset.mimeType};base64,...`）→ 追加到 `inputImages`（若满 10 张截断并 toast 提示）→ `mode` 切为 `'edit'` → `setPageTab('studio')` + toast 成功；**不改提示词等现有表单参数**。
    - `fillFormFromJob(job)`：用 `job.params` 覆盖 `prompt/model/size/quality/outputFormat/background/style`，`setSelectedTemplateId(job.templateId ?? null)`，保留当前 `inputImages`，`setPageTab('studio')`，若是图生图（`job.mode === 'edit'`）且当前 `inputImages` 为空只 toast 提示需重新上传参考图（不强制弹错误）。
    - `rerunFromJob(job)`：先 `fillFormFromJob` 逻辑（算好覆盖后的参数）：
      - 文生图（`job.mode === 'generate'`）：直接用 `job.params`（不带 `inputImages`）立即调 `POST /jobs` 新建任务并设为 `currentJob`、`pageTab='studio'`。
      - 图生图（`job.mode === 'edit'`）：若当前 `inputImages.length > 0` → 覆盖表单后用 `job.params + 当前 inputImages` 立即调 `POST /jobs` 并 toast 提示已使用当前参考图重新生成；若当前 `inputImages` 为空 → 仅覆盖表单并切为 `edit` 模式、`setPageTab('studio')`、toast.warning 提示需补充参考图后手动生成、**不调用接口**。
      - 共用纯函数 `planRerunFromJob(job, currentInputImages): { kind: 'submit', request: CreateJobRequest } | { kind: 'fillOnly', mode: 'edit', reason: 'missing-reference' }` 放 `image-studio-templates.ts` 或 `image-studio-models.ts` 供 `node --test` 直接断言。
    - `deleteAssetFromCanvas(asset)`：`confirmDialog` → `DELETE /assets/{assetId}` → 若 `currentJob` 存在则重新 `GET /jobs/{currentJob.id}` 更新 `currentJob`（若返回 job `assets` 为空，保留 job 但画布 `hasResult` 为 false 时显示「该任务暂无图片」占位而非报错）并 `loadRecentJobs()`、触发 `historyVersion` 递增刷新历史。
- 子组件文件：`studio-composer.tsx`（左侧创作设置全部控件，拖放区绑定在整个左侧面板根 div `onDragOver` preventDefault + `onDrop`）、`studio-canvas.tsx`（右侧画布全状态机、dock 9 项、底纹 3 态、适应/100%、`ImageLightbox`）、`studio-filmstrip.tsx`、`asset-image.tsx`（**`useAssetImageUrl(assetId)` 共享缓存 hook** + `<AssetImage>` 组件）、`prompt-library-view.tsx`、`template-editor-dialog.tsx`（`⌘/Ctrl+S` 保存，`keydown` 监听在 Dialog 挂载期间有效）、`save-template-dialog.tsx`（含 `QuickTemplatePicker` 与 `SaveTemplateDialog` 两个导出）、`history-view.tsx`。

**图片 Blob URL 共享缓存（`useAssetImageUrl`）**：
- 模块级 `Map<string, CacheEntry>`（`CacheEntry { url: string, refs: number, lastUsed: number, promise?: Promise<string> }`），上限 `MAX_CACHED_BLOBS = 24`。
- 获取：若缓存命中则 `refs++`、`lastUsed = Date.now()` 并直接返回；未命中则复用进行中的同一个 `fetchAssetBlob` Promise（同一张图同时被缩略图/画布请求只发一次网络请求！），完成后 `URL.createObjectURL(blob)` 存缓存，返回 `url`。
- 释放：组件卸载（或 `assetId` 变化）时 `refs--`；当 `refs === 0` 的条目数使缓存超过 24 个时，按 `lastUsed` 最旧顺序对 `refs === 0` 的条目 `URL.revokeObjectURL` 并移出缓存（正在使用 `refs > 0` 的绝不 revoke，避免画布裂图）。
- 图片元素加 `loading="lazy"`（历史卡片缩略图）与 `object-contain`，减少未入视口解码开销。

### 决策 7：i18n、文档与测试计划（与任务一一对应）
- i18n：`zh.json` / `en.json` 的 `dashboard` 对象内加 `"navImageGen": "生图"` / `"Image Generation"`；顶层同位置加 `"imageGen": { ... }`，两边键完全对称（约 190 键，含 `starters.<id>.title`、`starters.<id>.prompt`、`styles.<id>` 等）。后端返回的错误 message 为中文（与现有 Codex 管理接口一致），前端 `extractErrorMessage` 直接展示。
- 文档：`README.md`、`README.en.md`、`docs/使用指南.md`、`web-ui/admin-ui/src/components/docs/docsGuides.ts`（用文件内现成的 `copy(zh, en)` 或 `paragraphs` 双语结构——实施时先 Read `docsGuides.ts` 头部确认字段类型，按其真实结构添加一条管理端说明 entry，不臆造字段）。
- Rust 测试（全部无全局状态污染，通过纯函数与注入参数测试）：
  - `model.rs` 单测：12 组尺寸映射、显式 `size` 优先于档位后缀、`auto` 比例方向推导词（中/英关键词）、参数归一矩阵所有 400 与归一分支、参考图魔数/MIME/20MB 校验、PNG/JPEG/WebP/GIF 宽高解析、`build_upstream_body` JSON 精确断言（tool `model` 去后缀、`action`、风格只拼一次）。
  - `store.rs` 单测（临时目录 Drop 清理）：模板 CRUD/排序/`increment_template_usage` 不改 `updatedAt`、任务 `list_jobs` 组合筛选（`status`/`q` 含 `#123`/`model` 基础名匹配后缀）在分页前生效且越界页 `total` 准确、`create_job_if_below_limit(2, ...)` 并发/连续提交第 3 个被拒、独立 `.counter` 文件防复用（含手动把 `jobs.json` 写坏触发 `.corrupt-` 备份重建后新 ID 仍递增不复用）、删除 `.counter` 且删光任务后重启 `next_id` 仍靠现存 ID 或 counter 防复用、重启恢复 `queued/running` → `failed`、孤儿图片文件启动清理、进行中任务删除 `Conflict`、非 UUID `assetId` 拒绝。
  - `SseParser`：在 `src/openai/sse.rs` 补一个测试验证 `new_with_max_buffer(16 * 1024 * 1024)` 能解析超过 8MB 的单帧而 `new()`（8MB）拒绝该帧，且原有测试全部保持通过。
  - `src/codex/image_gen.rs` 测试（本地 `TcpListener` axum mock `responses_url`，参考 `service.rs:814-844` 写法）：
    - 验证发出的 body `model` 为 `gpt-5.6-luna`、`tools[0]` 字段正确。
    - `output_item.done` 与 `completed` 重复 → 返回 1 张图、成功账号 `stats.success_requests` 增加 1（断言 `record_success` 归属最终账号）。
    - `response.completed` 后服务器保持连接再发心跳不关闭 → 客户端在极短时间内（如 2s 内）返回成功，证明遇终态即 break 不挂起。
    - 单帧 9MB base64 SSE 事件完整解析不丢图；`\r\n\r\n` 分片到 3 个 TCP 写入中仍能解析。
    - 首账号 429 → 首账号 `cooldown_until` 非空、自动换第 2 账号成功；首账号 401 强制刷新失败（无 refresh_token 或 refresh 端点失败）→ 该账号被标记/记录错误不再无限复选并换号成功。
    - 付费号优先（池里 1 个 free + 1 个 plus → 首个请求发给 plus）与付费号不可用时回落 free。
    - HTTP 400 返回 `{"error":{"message":"The 'gpt-5.6-luna' model is not supported ..."}}` → **同一账号**上收到第 2 个请求且 `body.model == "gpt-5.5"`（mock 第 2 次直接成功）→ 断言账号没换、驱动已回退；HTTP 400 返回 `The 'gpt-image-2' model is not supported` → 立即失败且上游只收到 1 次请求；HTTP 400 普通参数错误 → 只 1 次请求；HTTP 200 `response.failed` → 失败且上游只收到 1 次请求（不换驱动不换号）。
  - `service.rs` + `handler.rs` 测试：
    - `with_limits` 注入 `job_timeout = Duration::from_millis(80)`，mock 上游延迟 5s 才回 → 断言 1s 内 job 变 `failed` 且 `errorMessage` 含「超时」（测试真实耗时 < 1s，不等 600s）。
    - `with_limits` 并发设 2，mock 上游信号量控制阻塞 → 连续提交 3 个合法任务：前 2 个变 `running`，第 3 个保持 `queued`，放行前 2 个后第 3 个执行完成。
    - 图生图提交 2 张 2MB 以上的 base64 参考图 → 完成后直接读取磁盘 `jobs.json` 原文断言不包含 `"base64,"`（参考图未落盘），`inputImageCount == 2`。
    - `guard_decision` 16 种组合全覆盖（重点断言 `(false, false, false, true)` 和 `(false, true, true, true)` 都返回 `403`）。
    - `axum::serve` 绑 `127.0.0.1:0` 起 `create_admin_router`（需 `AdminState` 用 `admin_psw = "test-pw"` 构造）+ `reqwest` 实测：无 `x-api-key` 返回 `401`；带 `x-api-key` 发送 body > 3MB（含参考图）不被 2MB 默认 limit 拦截（若临时设 `codex::set_enabled` 需用进程内 `static TEST_GATE_LOCK: Mutex<()>` 串行化这一个测试函数并在结束时恢复原值，仅此处一处用锁保护）；`guard_decision` 逻辑本身已在纯函数测试里覆盖，路由测试只需验证 401 与 >2MB body 放行到 handler（返回非 413 状态码即可）。
- 前端测试（`web-ui/admin-ui/scripts/image-studio.test.mjs` 一次在任务 7 写完纯函数部分，后续 UI 任务只在 `pnpm build` + 该测试上回归，不再反复往同一文件追加）：
  - 尺寸/档位/比例映射与反查（含自定义 `size` 返回 `null`）、`quality` 按模型归一、`buildJobsQuery` 参数裁剪、tags 解析去重截断 12、`selectTemplates` / `pickQuickTemplates` 排序过滤、8 套 starter 转换 `TemplateUpsert` 字段合法、`planRerunFromJob` 4 种分支（文生图直接 submit / 图生图有参考图 submit 带当前参考图 / 图生图无参考图 fillOnly 不发请求）全部断言。
  - `buildMainNavItems` / `resolveDashboardTabAfterCodexToggle` 纯函数测试：`codexEnabled=false` 菜单不含 `imagegen`、`true` 含且位于 `chat` 后、回退目标为 `credentials`。
  - `zh.json` / `en.json` 键集合递归对称（整文件所有 namespace）+ `dashboard.navImageGen` 存在断言。

## 风险 / 权衡

- **用量口径说明**：`record_success` 只累加 Codex 账号池的 `input_tokens`/`output_tokens` 计数（用于账号调用统计），不涉及对外 `sk-` API Key 计费与配额。`response.tool_usage.image_gen` 与 `response.usage` 取一（`image_gen` 存在且非零优先），只作账号池 token 量级参考，不与 `calculate_codex_cost` 文本价格公式混算成本（本页不展示估算金额）。
- **HTTP 非安全上下文**：管理端若部署在 `http://<ip>:8880`（如参考截图），`navigator.clipboard.write` 不可用 → 已在 `copyImageToClipboard` / `copyTextToClipboard` 中做显式降级（文本 `execCommand`、图片 toast 引导下载），不承诺 HTTP 下图片进剪贴板成功。
- **停机与恢复**：进程退出直接终止内存中 `spawn` 任务，重启时统一恢复 `queued/running` 为 `failed` 并清理孤儿文件，保证数据自愈。
- **图片体积与内存**：前端共享 Blob URL LRU（24 张上限、引用计数保护正在显示的图）+ 缩略图 `loading="lazy"`，避免同图重复 fetch 和无界 objectURL 驻留；不做服务端缩略图文件以控制实现范围。

## 迁移方案

- 无历史数据迁移，首次启动自动创建 `<config 父目录>/image_studio/`。回滚只需 revert 提交；旧版本二进制忽略 `image_studio/` 目录，磁盘已生成图片与 JSON 保留不删，不破坏任何既有配置与状态。

## 待决问题（Open Questions）

无。所有影响任务拆分与接口契约的问题均已在阶段 0 与用户确认，并在本轮提案审查修订中固化为唯一行为。
