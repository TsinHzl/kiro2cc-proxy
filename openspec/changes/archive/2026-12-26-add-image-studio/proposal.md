# 变更提案：add-image-studio

## 背景
管理端目前只支持对话演练场（`PlaygroundPage`），没有利用 Codex 账号池生成图片的入口。参考仓库 `../codex2api/` 已实现「生图工作台」（`/admin/images/studio`），其上游链路是复用 Codex 账号池调用 Responses API 的 `image_generation` 工具，与本仓库的 `CodexService` 架构天然契合。

本变更在管理端侧边栏新增「生图」页签（仅在设置页开启 Codex 代理 `codexEnabled` 时展示），提供文生图 / 图生图工作台、提示词模板管理与历史任务记录，并在后端复用现有 Codex 选号、令牌刷新、429 冷却与 SSE 解析能力完成上游生图。

## 目标范围
**在范围内：**
- **侧边栏「生图」入口与访问门控**（capability：`image-generation`；不修改历史遗留的 `openspec/specs/admin-ui/spec.md` 中「主要 4 个导航项」旧文本——该文本在当前 5 个基础菜单项时代已滞后，避免对 `### 需求：` 中文旧标题做 MODIFIED 引发归档匹配冲突，条件显隐规则完整声明在新 capability 中）：
  - 侧边栏「主要」分组在 `chat`（对话）之后条件插入「生图」项（`activeTab = 'imagegen'`），仅当 `useCodexEnabled()` 返回 `enabled === true` 时展示；`codexEnabled` 关闭（含热切换关闭、关闭后从模型页进入、直接刷新时默认回账号页）时不展示，且若当前正处于 `imagegen` 页则自动回退到 `credentials`。
  - 后端所有 `/api/admin/image-studio/*` 接口在 `crate::codex::enabled()` 为 `false` 时一律返回 `403`（优先于存储未就绪判断）；`crate::redact::Scope::current().any()`（隐私脱敏开启）时 `POST /jobs` 创建生成接口返回 `503` 拒绝外发（查询/删除/模板 CRUD 不受影响），与现有 Codex 直连安全策略一致；`queued + running` 在途任务达到 20 个时新建任务返回 `429` 防 base64 参考图内存积压。
- **页内子 tab（3 个）**：`工作台`（默认）、`提示词管理`、`历史任务`。页面内 `useState` 切换子视图，切换子 tab 保留创作草稿（切走侧边栏大 tab 再回来按现有 Dashboard 惯例卸载重置）。
- **工作台**（布局与交互参照截图及 `codex2api` `ImageStudio`）：
  - 左侧「创作设置」面板：文生图 / 图生图切换；提示词多行输入（字数统计、1–8000 字符校验、`⌘/Ctrl + Enter` 提交且忽略输入法组合态）；「给我灵感」（3 套内置灵感提示词+风格本地轮换）；支持粘贴 / 拖入图片（自动切图生图，最多 10 张）；图生图参考图面板（上传、拖拽、单张移除、清空）；选择模板下拉浮层（搜索、收藏优先、使用次数排序、最多展示 12 条）与存为模板弹窗（名称 + 标签）；模型下拉（`gpt-image-2`、`gpt-image-2.5-flare`、`gpt-image-2.5-sunburst`、`gpt-image-2.6`、`gpt-image-2.6-flare`、`gpt-image-2.6-sunburst`，默认 `gpt-image-2`）+ `1K / 2K / 4K` 档位；画面比例 4 档（自动 / 1:1 / 16:9 / 9:16）并按档位换算尺寸；8 个风格预设卡片（电影感写实、电商主图、透明贴纸、3D 潮玩、扁平图标、复古海报、动漫插画、极简壁纸，可反选清空）；「高级参数」折叠区（质量：常规 `auto/low/medium/high`，2.5/2.6 模型额外 `xhigh/max`；格式：`png/webp/jpeg`；背景：`auto/opaque/transparent`；自定义风格词输入）；底部摘要（格式 · 质量 · 风格名）+ 清空 + 生成图片主按钮。
  - 右侧「预览画布」：标题 + 任务编号 `#id` + 状态徽章；有结果时显示画布底纹切换（棋盘格 / 暗色 / 亮色）、100%/适应画布切换；主体按状态渲染空态灵感卡（3 张，点击填入灵感）、生成中占位与已用时秒表、失败错误信息与「填入编辑 / 重新生成」、多图缩略图切换与成品展示（点击调现有 `ImageLightbox` 放大预览）；悬浮工具 dock（放大预览、下载、继续编辑=把产出图加入当前参考图列表并切图生图、不覆盖提示词；复制图片、复制提示词、填入编辑、重新生成、存为模板、删除单张产出图片——调 `DELETE /assets/{assetId}` 删除该资产记录与文件并刷新当前任务展示）。其中「填入编辑」与「重新生成」均先以任务参数覆盖表单：文生图「重新生成」立即提交；图生图「重新生成」在表单当前有参考图时带当前参考图立即提交并 toast 说明，无参考图时只回填表单切图生图并提示补图、不发请求。底部信息栏展示实际分辨率（图片头解析的 `actualSize` 优先）· 格式 · 大小、模型 · 耗时。
  - 底部「最近任务」横向卡片栏：展示最近 12 条任务（当前任务置顶），点击只切换画布当前任务（不回填表单）；「查看全部」切到「历史任务」子 tab；刷新按钮；存在 `queued/running` 任务时每 4s 轮询（页面可见且防重入）。
- **提示词管理子 tab（仅「我的模板」）**：搜索、标签筛选、只看收藏、排序（最近更新 / 使用最多 / 名称）、网格 / 列表切换、精选起步模板（8 套内置，可单套存入或一键全部导入）；模板卡片支持「开始创作」（套用参数并跳回工作台）、收藏切换、编辑/新建弹窗（含模型档位、比例、风格预设、质量/格式/背景）、复制副本、复制提示词、删除（二次确认）。模板 ID 为正整数（u64 单调递增不复用）。
- **历史任务子 tab**：服务端分页（每页 20 条）+ 状态分段筛选（全部 / 排队中 / 生成中 / 已完成 / 失败）+ 关键词搜索（提示词 / 模型 / 错误信息 / `#id`）+ 模型筛选；卡片展示缩略图、参数摘要、耗时、时间、错误/警告信息；支持查看/回到画布预览、下载、继续编辑、复制提示词、填入编辑、重新生成、删除任务（`queued/running` 状态返回 `409` 拒绝删除，确认后连带删除其磁盘图片文件）。
- **后端管理与存储**：
  - 新增管理端路由组 `/api/admin/image-studio/*`（挂 `admin_auth_middleware`，单独 `DefaultBodyLimit` 48MB 以容纳多张 base64 参考图）。
  - 模板持久化到 `<config 父目录>/image_studio/templates.json`（`atomic_write`，含内嵌文件结构在内的所有 JSON 字段统一 camelCase），任务元数据持久化到 `image_studio/jobs.json`（不含参考图 base64），独立的 `templates.counter` / `jobs.counter` 计数器文件先原子落盘再发号以保证删除或 JSON 损坏恢复后 ID 均不复用；图片二进制写入 `image_studio/assets/<asset_uuid>.<ext>`（文件名仅用服务端生成 UUID + 白名单扩展名，防路径穿越），启动时顺带清理 `assets/` 下无任务引用的孤儿 UUID 文件。
  - 任务执行模型：创建任务接口立即写入 `queued` 记录并返回 `{ job }`，后台 `tokio::spawn` 异步执行（限制全局并发生图数 ≤ 2，超出在内存队列中保持 `queued`），前端 4s 轮询获取进度与结果；服务启动时将上次遗留的 `queued/running` 标记为 `failed`（`服务重启导致任务中断`）。
  - 上游调用：新建 `src/codex/image_gen.rs`，在 `impl CodexService` 新增生图方法，直接复用 `send_via`（自带 401 强制刷新重试、429 冷却落账、额度响应头更新）+ 池级多账号轮换（付费号优先、free 兜底，最多 3 个不同账号），调用 Codex Responses 上游（`self.responses_url`），复用参数化后的 `SseParser::new_with_max_buffer(32MB)`（默认 8MB 上限不变，避免影响现有链路，同时防止 4K 大图单帧超限丢帧），收到终态立即结束读取，按 `output_index` / `id` 去重收集 `response.output_item.done` 与 `response.completed` 中 `type == "image_generation_call"` 项的 `result`（base64），读取 `response.tool_usage.image_gen`（无则 `response.usage`）统计 input/output token 并调 `store.record_success` 归属到最终成功账号。
- **配套**：中英文 i18n（`dashboard.navImageGen` + 顶层 `imageGen` namespace，zh/en 键严格对称）；后端单元测试（参数校验、尺寸/档位映射、模型后缀剥离、驱动模型回退、SSE 图片提取与错误分类、存储 CRUD 与 ID 防复用、文件清理、鉴权与开关拦截，上游用本地 mock axum server）与前端 `scripts/*.test.mjs`（尺寸/比例映射纯函数、模板筛选排序、`codexEnabled` 显隐与回退）；`README.md`、`README.en.md`、`docs/使用指南.md`、管理端内置文档补一段生图页说明。

**不在范围内：**
- 图库子 tab 及独立图库接口（`GET /assets` 列表页、「从图库选择参考图」弹窗均不做；模板/历史中的图片读取与删除仅服务于工作台展示与历史记录）。
- 「提示词管理」下的 GitHub 来源二级 tab 与任何 GitHub 拉取/解析功能。
- 后端本地图像超分放大（`upscale` 参数与 `image` crate 不引入）、`strict_size` / `upscale_fit`；2K/4K 通过上游 `size` 参数（模型 `size` 约束内）实现。
- 高级参数中的「API Key 归属」选择（管理端直接用 Codex 账号池，不涉及本站 `sk-` 子 Key 额度扣费）与 `n > 1` 多图数量控件（后端保留单次 1 张请求，UI 不提供数量选择）。
- 公开生图门户（`/image-studio`，面向 `sk-` 子 Key 用户的独立页面）、OpenAI `/v1/images/generations` 对外协议端点。
- PNG 失败自动降级 JPEG 重试（保留原有明确错误返回给用户，避免隐藏格式变化）。

## 技术方案
- **后端模块归属**：
  - `src/image_studio/`（新建模块，`src/main.rs` 声明 `pub mod image_studio;`）：`model.rs`（DTO、常量、尺寸/模型/参数校验纯函数）、`store.rs`（`ImageStudioStore`：模板与任务的 JSON 索引 + 互斥锁 + `atomic_write` + 计数器防复用 + 图片文件读写删 + 中断恢复）、`service.rs`（`ImageStudioService`：内含 store 与并发 Semaphore，负责任务执行编排、调用上游生图、图片文件落盘与尺寸头解析）、`handler.rs`（axum handler 与参数校验）。
  - `src/codex/image_gen.rs`（新建子模块）：在 `impl CodexService` 上新增 `pub(crate) async fn generate_image_upstream(...)`，内部复用 `self.store`、`self.refresh_account` 与 `self.send_via`（自动获得请求头、401 刷新重试、429 冷却、额度头更新；仅将 `service.rs` 中 `send_via` 与 `REFRESH_BEFORE_REQUEST_SECS` 的可见性放宽为 `pub(super)`，函数体不改）做多账号与多驱动模型轮换，并用独立的 32MB 帧缓冲 SSE 解析器提取图片 base64、`revised_prompt` 与 token usage，不改 `MODELS` 常量表。`src/codex/account.rs` 增加 `pub(crate) fn pick_prefer_paid` 优先选择非 free 套餐账号（无可用付费号时回落全部可调度号）。
  - `AdminState` 新增 `pub image_studio: Option<Arc<ImageStudioService>>` 与 builder `with_image_studio`；`src/main.rs` 在 `throttle_data_dir.join("image_studio")` 初始化（失败仅记录 error 日志并禁用该功能，不阻止服务启动，handler 返回 `503`）。
  - `src/admin/router.rs` 新增 `image_studio_routes` 子 Router：`DefaultBodyLimit::max(48 * 1024 * 1024)` + `admin_auth_middleware`，merge 进 `create_admin_router`。
- **上游请求体映射**（对齐 `codex2api` 实测协议）：
  - 外层 `model` 为文本驱动模型：候选序列固定 `["gpt-5.6-luna", "gpt-5.5", "gpt-5.6-terra", "gpt-5.6-sol", "gpt-6-astra"]`（全部在本仓库 `MODELS` 内），首选 `gpt-5.6-luna`。仅当 `send_via` 返回 HTTP `400` 且用正则 `(?i)the '([^']+)' model is not supported` 从 `error.message`/`detail`/`message` 提取出的模型名等于当前驱动模型（且非 `gpt-image-*`）时，**在同一账号上原地**按序换下一个未拒绝的驱动模型重试；该账号候选驱动全部用尽后才换下一账号（最多 3 个不同账号）。其他 400（如点名 `gpt-image-*` 工具模型不支持、提示词内容违规）与 HTTP 200 流内失败不换号不换驱动直接报错。
  - `tools: [tool]`：`tool.type = "image_generation"`、`action = "generate" | "edit"`、`model = 去掉 -2k/-4k 后缀后的基础 gpt-image-* 模型`；非 `auto` 时写入 `size`（1K: 1024x1024 / 1536x864 / 864x1536；2K: 2048x2048 / 2560x1440 / 1440x2560；4K: 2880x2880 / 3840x2160 / 2160x3840）、`quality`、`background`，始终写入 `output_format`（默认 `png`）。
  - `size` 后端校验：显式非 `auto` 的 `size` 优先（即使与 `model` 的 `-2k`/`-4k` 后缀不一致）；`gpt-image-2` 前缀模型要求两边 16 的倍数、总像素 ≤ 8,294,400、长短边比 ≤ 3:1（违反返回 `400`），非 `gpt-image-2` 前缀模型仅要求正整数 `宽x高`。`model` 非 `gpt-image-` 前缀归一为 `gpt-image-2`；`quality` 非枚举值返回 `400`、非 2.5/2.6 前缀模型传 `xhigh`/`max` 归一为 `high`；`outputFormat` 仅 `png/webp/jpeg`、`background` 仅 `auto/opaque/transparent`。
  - `input`：`[{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": prompt + "\n\nStyle guidance: " + style（style 非空时） }, ...input_images.map(url => ({ "type": "input_image", "image_url": url }))] }]`；参考图 data URL 仅允许 `image/png`、`image/jpeg`、`image/webp`、`image/gif` 且单张 base64 解码后 ≤ 20MB。
  - 其余顶层字段：`instructions: ""`、`stream: true`、`store: false`、`parallel_tool_calls: true`、`reasoning: { "summary": "auto" }`、`include: ["reasoning.encrypted_content"]`、`tool_choice: { "type": "image_generation" }`（不调用 `prepare_body` 以免 `normalize_effort` / 字段裁剪干扰生图 tool 参数；仅复用 `send_via` 的头部与连接管理）。
  - 错误处理：上游未返回图片时，汇总模型 `output_text`（截断 600 字符）与终态 `incomplete`/`failed` 原因生成可读错误，存入 `job.errorMessage`；用 `tokio::time::timeout(600s)` 包裹**整个上游任务（含多驱动/多账号轮换与 SSE 流读取）总时长**（`ImageStudioService` 的 `job_timeout` 字段默认 600s、测试可注入短毫秒值，避免测试真等 600s）。
- **前端模块与 UI 约束**：
  - 遵循 `DESIGN.md`：Tailwind 原子类 + 现有设计令牌（`bg-chat-canvas`、`bg-surface-2/3`、`text-ink/ink-2/ink-3`、`text-brand`、`bg-brand`、`text-brand-fg`、`bg-ok-soft text-ok`、`bg-danger-soft text-danger` 等），不新增色值 token 到 `index.css`（无需改对比度脚本矩阵，仍跑 `pnpm check:contrast` 确认零回归）。
  - 共享原语：`PageHead`（传齐必填 `crumb`、`title = t('imageGen.title')`、`note = t('imageGen.subtitle')`、`actions` 放页面内 3 个子 tab 的 `Segmented`）、`Card`/`PANEL`、`Button`、`Input`、`Select`、`Badge`、`Dialog` 系列、`confirmDialog`、`toast`、`SearchBox`、`Segmented`、`Pager`、`ImageLightbox`（放大预览）、`lucide-react` 图标；多行输入 `<textarea>` 复用 `cn(FIELD_BOX, 'h-auto resize-y py-2 ...')` 与 `system-prompts-page.tsx` 现有惯例。
  - 文案全部走 `t('imageGen.*')`（灵感提示词等示例文本在 zh/en 各写对应语言文案），图标按钮带 `aria-label`。
  - 图片展示与下载：历史图片 URL 为 `/api/admin/image-studio/assets/{id}/file`（需鉴权），前端 `useAssetImageUrl` hook 经模块级共享缓存（同图复用同一个 fetch Promise、引用计数保护使用中的 URL、上限 24 张 LRU 回收空闲 objectURL）拉取 Blob 生成 objectURL，避免缩略图/画布重复拉取大图；下载/复制用带 `x-api-key` 的 `fetch` 获取 Blob 后 `saveBlob` 或 `navigator.clipboard.write`。文本复制在非 HTTPS 环境降级 `execCommand('copy')`，图片复制在非安全上下文不可用时明确 toast 引导下载。

## 预期影响
- **现有功能**：不改动 Kiro 链路、不改 `src/codex/models.rs::MODELS`、不改对外四个推理入口的分流逻辑、不改 `codexEnabled` 开关本身语义。`SseParser` 只新增可选容量的构造方法（默认 `new()` 行为完全不变），`CodexService` 只把 `send_via`/`REFRESH_BEFORE_REQUEST_SECS` 可见性放宽为 `pub(super)`（函数体不动）；前端 `DashboardTab` 类型收敛到 `src/components/dashboard/dashboard-nav.ts` 一处定义（同步更新 `use-balance-fetcher.ts` 的重复类型），`dashboard.tsx` 增加条件菜单项、清理 5 个详情状态与三元分支。
- **磁盘与性能**：生图图片落盘在 `--config` 父目录 `image_studio/assets/`，默认不自动清理历史图片（用户可在历史任务中手动删除任务连带清理文件）；生成请求并发限制 2，避免打爆 Codex 账号额度；模板 JSON 与任务 JSON 在互斥锁内原子写入，任务数上限保留最近 1000 条（超出时删除最旧且非进行中任务及其图片文件，避免 JSON 无限膨胀）。
- **兼容性**：纯增量功能；`codexEnabled` 默认关闭，升级后默认不可见，不改变任何现有页面默认行为。

## 风险
- **上游协议差异与模型下线**：`gpt-image-2.6*` 等模型名部分来自参考仓库清单，若某账号上游不支持工具模型会返回 400 → 返回明确错误文案展示在画布与历史任务中，不盲目换驱动或换号；文本驱动模型 `gpt-5.6-luna` 若被 HTTP 400 正则明确点名不支持 → 在同一账号原地按回退列表更换驱动模型重试，全部候选用尽再换号。
- **大图 SSE 与连接挂起**：4K PNG base64 单帧可能超过现有 `SseParser` 默认 8MB → 使用 `SseParser::new_with_max_buffer(32MB)` 复用已验证的跨 chunk CRLF 扫描，不修改 `new()` 默认行为；收到终态立即 break 不等待 EOF，外层 600s 总超时兜底防流式 body 无限挂起。
- **内存与磁盘膨胀**：每个排队任务在内存持有最多 10 张参考图 data URL → 用 `create_job_if_below_limit` 锁内原子限制 `queued + running` ≤ 20（超出返回 429）；历史任务上限保留最近 1000 条（超出删最旧非进行中任务及其图片文件）；`jobs.json` 不存参考图 base64，独立 `.counter` 文件保证损坏恢复后 ID 不复用，启动清理孤儿文件。
- **用量与计费口径**：`record_success` 只累加 Codex 账号池的 token 计数（`tool_usage.image_gen` 优先），不扣对外 `sk-` API Key 额度、不与文本价格公式混算美元成本；2K/4K 不做本地超分，信息栏优先展示解析到的真实像素尺寸避免误导。
- **HTTP 非安全上下文**：管理端部署在 `http://<ip>` 时浏览器限制剪贴板写入 → 文本复制降级 `execCommand`，图片复制不可用时明确 toast 引导下载，下载与预览均走带鉴权头的 `fetch` Blob，不受混合内容限制。
