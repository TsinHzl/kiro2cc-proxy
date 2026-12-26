# 生图工作台规范 (image-generation)

## Purpose
为管理端提供基于 Codex 账号池的生图工作台能力，涵盖侧边栏条件入口、文生图与图生图创作、提示词模板管理与历史任务持久化查询，并明确 `codexEnabled` 开关、隐私脱敏与访问鉴权边界。

## Requirements
### Requirement: 侧边栏「生图」入口条件显隐与回退
The system SHALL 仅在 Codex 代理开关 `codexEnabled` 开启时在管理端侧边栏「主要」分组展示「生图」导航项（文案随界面语言为中英对应的「生图」/「Image Generation」），并 MUST 在 `codexEnabled` 变为关闭时隐藏该项、若当前正处于生图页则回退到「账号管理」页。

#### Scenario: Codex 开关关闭时不展示生图入口
- **GIVEN** `GET /api/admin/config/codex-enabled` 返回 `{ "enabled": false }`
- **WHEN** 管理端侧边栏渲染
- **THEN** 「主要」分组不渲染「生图」导航项，其余既有导航项与顺序保持不变

#### Scenario: 开启 Codex 开关后展示并可进入生图页
- **GIVEN** `codexEnabled` 已开启（接口返回 `{ "enabled": true }`）
- **WHEN** 用户点击侧边栏「生图」导航项
- **THEN** 主内容区展示生图工作台页面（清空 `detailKeyId` / `detailCredentialId` / `dailyView` / `failureLogCredentialId` / `throttleLogCredentialId`，不落入日志详情或账号列表兜底分支），侧边栏「生图」项呈激活态，默认选中「工作台」子标签

#### Scenario: 生图页停留期间关闭 Codex 开关
- **GIVEN** 用户当前处于「生图」页面
- **WHEN** `codexEnabled` 查询结果更新为 `enabled: false`（例如在设置页关闭开关后失效缓存）
- **THEN** 侧边栏「生图」项消失，且当前激活页回退为「账号管理」（`activeTab === 'credentials'`）

### Requirement: 生图接口的鉴权与开关门控
The system SHALL 将生图工作台的所有管理接口挂载在 `/api/admin/image-studio/` 前缀下并要求管理员密码鉴权；当 `codexEnabled` 关闭时 MUST 拒绝所有生图接口请求并返回 `403`（优先于存储未就绪判断），当隐私脱敏开关（`redactSecrets` 或 `redactPersonal`）开启时 MUST 拒绝创建生图任务并返回 `503` 而不向外部上游发送任何请求。

#### Scenario: 未携带或携带错误管理密码
- **WHEN** 请求 `/api/admin/image-studio/templates` 或 `/api/admin/image-studio/jobs` 未带有效 `x-api-key` / `Authorization: Bearer` 管理凭据
- **THEN** 返回 `401`，不执行任何读写或上游调用

#### Scenario: Codex 代理关闭时拒绝生图接口
- **GIVEN** 请求携带有效管理密码，但运行时 `codexEnabled` 为 `false`（即使此时生图存储初始化失败未就绪）
- **WHEN** 调用任意 `/api/admin/image-studio/*` 接口
- **THEN** 返回 HTTP `403` 及 `error.message` 指明 Codex 代理未开启

#### Scenario: 隐私脱敏开启时拒绝发起生成
- **GIVEN** `codexEnabled` 为 `true` 且隐私脱敏开关（`redactSecrets` 或 `redactPersonal` 任一为 true）开启
- **WHEN** 调用创建文生图或图生图任务接口
- **THEN** 返回 HTTP `503`，`error.message` 提示隐私脱敏开启时不支持 Codex 生图直连
- **AND** 不向上游发送请求、不写入新任务记录

#### Scenario: 在途任务积压超限时拒绝新建任务
- **GIVEN** 当前状态为 `queued` 或 `running` 的在途任务数已达到 20 个
- **WHEN** 继续调用 `POST /api/admin/image-studio/jobs`
- **THEN** 返回 HTTP `429`，`error.message` 提示任务队列已满请稍后再试，不创建新任务

#### Scenario: 查询与删除操作不受脱敏开关拦截
- **GIVEN** 隐私脱敏开关开启，存在已生成的历史任务与模板
- **WHEN** 调用模板 CRUD、任务列表/详情查询、历史任务删除、图片文件读取或删除接口
- **THEN** 接口正常执行并返回对应结果（不触发上游调用）

### Requirement: 提示词输入、灵感与参考图规则
The system SHALL 在工作台支持文生图与图生图两种模式；提示词去除首尾空白后 MUST 为 1～8000 个字符；参考图总数上限 10 张，支持通过文件选择、粘贴与拖入方式添加；前端「图生图」模式（无参考图时前端拦截，后端以 `inputImages` 非空判定图生图）要求至少 1 张参考图。

#### Scenario: 提示词为空或超长
- **WHEN** 提交提示词为空字符串/纯空白，或字符数超过 8000
- **THEN** 前端阻止提交并给出提示；直接调用后端接口时返回 HTTP `400` 且不创建任务

#### Scenario: 图生图缺少参考图
- **GIVEN** 用户切换到「图生图」模式但未添加参考图
- **WHEN** 点击生成
- **THEN** 前端提示需上传参考图并阻止提交、不发出请求

#### Scenario: 粘贴或拖入图片自动切换图生图与超量截断
- **GIVEN** 用户处于工作台页面（非弹窗打开状态）
- **WHEN** 在页面粘贴剪贴板图片，或将图片文件拖入左侧创作设置面板（含提示词输入区）
- **THEN** 自动切换为「图生图」模式、将图片以 data URL 追加到参考图列表；若追加后超过 10 张则只保留前 10 张并 toast 提示超出部分已忽略，同时显示已切换图生图提示

#### Scenario: 参考图格式与大小限制
- **WHEN** 提交的参考图不是合法的 `data:image/(png|jpeg|webp|gif);base64,...` 格式、图片魔数与声明 MIME 不匹配、解码后为空或单张超过 20MB，或参考图数量超过 10 张
- **THEN** 后端返回 HTTP `400` 并说明具体原因

### Requirement: 提示词灵感与风格预设
The system SHALL 提供「给我灵感」本地轮换（3 套内置提示词与对应风格）与 8 个风格预设（电影感写实、电商主图、透明贴纸、3D 潮玩、扁平图标、复古海报、动漫插画、极简壁纸），风格词 MUST 在发往上游前以 `\n\nStyle guidance: <style>` 形式拼接到提示词末尾，且只拼接一次。

#### Scenario: 点击给我灵感
- **WHEN** 用户连续点击「给我灵感」按钮
- **THEN** 提示词框依次填入 3 套内置灵感文案并设置对应风格预设，循环轮换，清空已选模板关联，不自动发起生成，也不改变当前模型与画面比例

#### Scenario: 风格预设选择、反选与提交拼接
- **GIVEN** 用户提示词为 `一只猫`
- **WHEN** 选中「电影感写实」预设并提交
- **THEN** 请求中 `style` 为该预设对应的英文风格串，上游 `input_text` 为 `一只猫\n\nStyle guidance: <该英文风格串>`
- **WHEN** 再次点击同一预设并提交
- **THEN** 风格清空，上游 `input_text` 仅为 `一只猫`（不带 `Style guidance`）

### Requirement: 模型、尺寸档位与画面比例映射
The system SHALL 提供基础模型下拉（6 个 `gpt-image-*` 型号，默认 `gpt-image-2`）与 `1K / 2K / 4K` 档位选择，并通过画面比例（自动 / 1:1 / 16:9 / 9:16）确定 `size`（`auto` 或具体 `宽x高`）与 `model`（基础模型名或带 `-2k`/`-4k` 后缀的档位别名）；传给上游 `image_generation` 工具的 `model` 必须是去掉档位后缀的基础模型名。高级参数 MUST 提供质量、格式、背景与自定义风格输入，MUST NOT 展示本地超分放大或 API Key 归属选项。

#### Scenario: 档位与比例到像素尺寸映射
- **WHEN** 用户分别选择 1K / 2K / 4K 档位并搭配非自动比例（1:1、16:9、9:16）提交
- **THEN** 表单生成的 `size` 分别为 1K `1024x1024` / `1536x864` / `864x1536`、2K `2048x2048` / `2560x1440` / `1440x2560`、4K `2880x2880` / `3840x2160` / `2160x3840`，同时 `model` 分别为基础模型、`<基础>-2k`、`<基础>-4k`
- **AND** 传给上游 `image_generation` 工具的 `model` 为基础模型名（不含 `-2k`/`-4k` 后缀）、`size` 等于上述像素尺寸

#### Scenario: 显式 size 优先与 auto 比例推导规则
- **WHEN** 请求同时携带非 `auto` 的显式 `size` 与带 `-2k`/`-4k` 后缀的 `model`（例如 `model: "gpt-image-2-4k"`, `size: "1024x1024"`）
- **THEN** 上游工具的 `size` 以显式 `size`（`1024x1024`）为准，`model` 字段保留档位后缀归属用于存储/回填，`tools[0].model` 只取去掉后缀的基础模型名（后端不用档位覆盖显式 `size`）
- **GIVEN** 用户选择画面比例「自动」（`size: "auto"`）、质量「自动」、背景「自动」，输出格式为 `png`
- **WHEN** 创建任务并构造上游工具参数
- **THEN** 工具不包含 `quality` 与 `background` 字段，包含 `output_format: "png"`
- **AND** 若基础模型以 `gpt-image-2` 为前缀（工作台全部 6 个模型均满足，含 2.5/2.6 系列），后端按档位（无后缀为 1K，`-2k` 为 2K，`-4k` 为 4K）与提示词方向关键词（方形词→square、竖向/海报词→portrait、横向/壁纸/电影感词→landscape、无命中默认 square）推导写入 `size`（1K `1024x1024`/`1536x864`/`864x1536`；2K `2048x2048`/`2560x1440`/`1440x2560`；4K `2880x2880`/`3840x2160`/`2160x3840`）；若 API 直传非 `gpt-image-2` 前缀的基础模型且 `size` 为 `auto`，则不写 `size` 字段

#### Scenario: 参数校验与归一化矩阵
- **WHEN** 直接调用 `POST /jobs` 接口传入下列值，系统 MUST 按统一矩阵处理：
  - `model` 不以 `gpt-image-` 开头 → 归一为 `gpt-image-2`（不报错）
  - `size` 非 `auto`/`""` 时：若模型基础名为 `gpt-image-2` 前缀则校验 `宽x高`、两边为 16 的倍数、总像素 ≤ 8,294,400、长短边比 ≤ 3:1（违反任一返回 `400`）；非 `gpt-image-2` 前缀模型仅要求 `宽x高` 正整数格式（不满足返回 `400`）
  - `quality`：合法枚举为 `auto`/`low`/`medium`/`high`/`xhigh`/`max`（`""` 视同 `auto`）；传其他非枚举字符串（如 `ultra`）返回 `400`；若模型非 2.5/2.6 系（即非 `gpt-image-2.5` 和 `gpt-image-2.6` 前缀）而传入 `xhigh`/`max`，归一为 `high` 不报错
  - `outputFormat`：`""` 归一为 `png`；仅允许 `png`/`webp`/`jpeg`，其他值返回 `400`
  - `background`：`""` 归一为 `auto`；仅允许 `auto`/`opaque`/`transparent`，其他值返回 `400`

#### Scenario: 画质档位可用性随模型变化
- **GIVEN** 当前模型基础名为 `gpt-image-2.5-flare`、`gpt-image-2.5-sunburst`、`gpt-image-2.6`、`gpt-image-2.6-flare` 或 `gpt-image-2.6-sunburst`
- **THEN** 质量选项包含 `xhigh` 与 `max`
- **WHEN** 当前质量为 `xhigh` 或 `max` 时切换到 `gpt-image-2`
- **THEN** 质量自动回退为 `high`

### Requirement: 上游生图协议、账号池调度与结果解析
The system SHALL 通过 Codex 账号池向上游 Codex Responses 端点（`/responses`）发送流式请求调用 `image_generation` 工具完成生图，文本驱动模型 MUST 默认使用 `gpt-5.6-luna` 且仅在 HTTP 400 响应明确点名该驱动模型不支持时按候选序列在同一账号原地回退；图片结果 MUST 从 SSE 的 `response.output_item.done` 或 `response.completed` 中 `type == "image_generation_call"` 项的 `result` 提取并去重。

#### Scenario: 文生图上游请求结构
- **WHEN** 后端执行文生图任务
- **THEN** 向上游 Responses 端点发送的请求满足：`stream: true`、`store: false`、`tool_choice: { "type": "image_generation" }`，`tools` 含且仅含一个 `type: "image_generation"`、`action: "generate"`、`model` 为基础 `gpt-image-*` 的工具对象，`input` 为单条 user 消息且 `content[0]` 为含拼接后提示词的 `input_text`，参考图（若有）以 `input_image`（`image_url` 为 data URL）追加在其后

#### Scenario: 图生图上游请求结构
- **GIVEN** 图生图任务带有 2 张参考图（`inputImages` 非空）
- **WHEN** 后端执行图生图任务
- **THEN** 上游工具 `action` 为 `"edit"`，`input[0].content` 依次为 1 个 `input_text` 与 2 个 `input_image`（顺序与提交一致）

#### Scenario: 账号轮换、令牌刷新与成功记账
- **GIVEN** 账号池中有多个可调度账号（优先后端挑非 `free` 套餐账号，无可用非 `free` 账号再回落全部可调度账号），首个账号返回 429 或 5xx 或网络错误
- **WHEN** 后端发送生图请求
- **THEN** 按现有 Codex `send_via` 语义更新 429 冷却或额度头，并在最多 3 个不同账号内换号重试；若 `send_via` 返回 `401`（含首次 401 强制刷新令牌失败直接返回 401 的情况），换下一账号前 MUST 将该账号标记为 `Unauthorized`（若有 refresh token 且刷新失败）或调用 `record_error` 记录失败，避免坏账号被反复选中；最终成功时按 `response.tool_usage.image_gen`（无 `image_gen` 或非对象时回退 `response.usage`）的 token 数调用 `record_success` 归属到最终成功的账号；`send_via` 已在 HTTP 非 2xx 分支落账过的错误不再重复调用 `record_error`，仅对 HTTP 200 但流内失败/无图的情况调用一次 `record_error`

#### Scenario: 驱动主模型被 HTTP 400 点名不支持时同账号回退
- **GIVEN** 当前驱动模型为 `gpt-5.6-luna`，某次 `send_via` 返回 `Err(Rejected { status: 400, body })`，且从 `body` 的 `error.message` / `detail` / `message` 字段用正则（不区分大小写）`the '([^']+)' model is not supported` 提取出的模型名与 `gpt-5.6-luna` 相等（大小写不敏感）
- **WHEN** 后端处理该响应
- **THEN** 不换账号，在**同一账号**上用候选回退序列 `["gpt-5.6-luna", "gpt-5.5", "gpt-5.6-terra", "gpt-5.6-sol", "gpt-6-astra"]` 中下一个未试过的驱动模型原地重发请求；该账号上全部候选驱动都被拒后才换下一账号（同一任务最多尝试 3 个不同账号），仍全败则任务失败
- **AND** 若 HTTP 400 提取出的被拒模型是 `gpt-image-*`（工具模型不被支持）或正则未命中（如提示词内容违规 400），MUST NOT 触发驱动回退，直接返回失败；SSE 流内（HTTP 200）事件失败同样不触发驱动回退

#### Scenario: 从 output_item.done 与 completed 去重提取并遇终态即止
- **GIVEN** 上游 SSE 先发送了 `response.output_item.done`（含 `image_generation_call.result`），随后 `response.completed` 中 `output` 为空数组或重复包含同一项，且 `response.completed` 之后上游继续挂连接发送心跳
- **WHEN** 后端解析事件流
- **THEN** 按 `output_index` 或 `item.id` 合并去重后仅保留一份该图片，base64 解码成功并落盘；收到 `response.completed` / `response.failed` / `error` / `response.incomplete` 任一终态处理完后立即结束读取（不等待连接关闭）；若正常结束但没有任何有效图片，则任务判为失败并给出可读错误信息

#### Scenario: SSE 单帧大图与跨 chunk CRLF 解析
- **GIVEN** 上游发送单个 `data:` 事件帧大于 8MB 但不超过 32MB（例如 4K PNG 的 base64），且 `\r\n\r\n` 帧边界跨多个网络 chunk 拆分到达
- **WHEN** 后端读取该 SSE 流
- **THEN** 能完整解析该帧并提取图片，不因 8MB 上限丢帧或跨 chunk CRLF 边界错切

### Requirement: 异步任务执行、状态流转与历史查询
The system SHALL 在创建任务接口返回 `200` 时立即生成 `queued` 状态的任务记录并异步执行，任务状态依次为 `queued` → `running` → `succeeded` 或 `failed`；整个上游调用任务（含多驱动/多账号轮换与 SSE 流读取）的总超时为 600 秒；前端在存在进行中任务时每 4 秒轮询（页面不可见时不轮询），服务重启后遗留的 `queued` / `running` 任务 MUST 被标记为 `failed`。

#### Scenario: 创建任务立即返回 queued
- **WHEN** 用户提交合法的生图请求（文生图 `inputImages` 为空，或图生图 `inputImages` 非空）
- **THEN** 接口在任务完成前即返回 `200` 与 `{ "job": { "id": <正整数>, "status": "queued", ... } }`，前端画布立即展示生成中状态与计时

#### Scenario: 任务成功完成并落盘
- **WHEN** 上游成功返回图片 base64
- **THEN** 图片二进制写入数据目录 `image_studio/assets/` 下以服务端生成 UUID 命名的文件，任务更新为 `succeeded`、记录 `durationMs` 与实际宽高/字节数/格式，任务查询响应中的 `assets` 包含该图片元数据，前端画布展示成品与底部信息栏（分辨率 · 格式 · 大小、模型 · 耗时）

#### Scenario: 任务失败与超时展示
- **WHEN** 上游返回错误、600s 内未完成被总超时取消、或流中断无图片
- **THEN** 任务更新为 `failed` 并记录 `errorMessage` 与 `durationMs`，画布展示错误原因及「填入编辑」按钮（「重新生成」对文生图可直接重跑，对图生图按参考图可用规则处理）

#### Scenario: 历史任务筛选与分页
- **WHEN** 用户在「历史任务」子标签按状态（全部 / 排队中 / 生成中 / 已完成 / 失败）、关键词（提示词、模型、错误信息、`#id`）与模型筛选并翻页
- **THEN** 列表仅展示符合条件的任务（筛选在服务端分页前完成，`total` 为筛选后总数，每页 20 条），支持查看画布详情、下载、继续编辑、填入编辑、重新生成

#### Scenario: 填入编辑、继续编辑与重新生成的参数来源规则
- **WHEN** 用户对某任务触发「填入编辑」、「继续编辑」或「重新生成」
- **THEN** 「填入编辑」与「重新生成」都先用该任务的参数（`prompt`、`model` 含档位后缀、`size`、`quality`、`outputFormat`、`background`、`style`）覆盖左侧创作表单草稿；「继续编辑」只把该产出图作为参考图加入当前表单参考图列表（超过 10 张截断并提示）、切换为图生图模式、跳回工作台子标签，保留当前提示词等参数不覆盖
  - 若任务为文生图（`mode === "generate"`）：「填入编辑」仅回填不提交；「重新生成」覆盖表单后立即以覆盖后的文生图参数新建任务提交
  - 若任务为图生图（`mode === "edit"`）：因参考图原图 data URL 不落盘，若当前表单已有参考图则「重新生成」保留当前参考图列表立即提交并 toast 提示将使用当前参考图；若当前表单参考图为空，「重新生成」仅回填参数到表单（切为图生图模式）、toast 提示需先补充参考图、不自动发出请求（用户手动补图后点生成）；「填入编辑」对图生图保留当前参考图列表并切到图生图模式

#### Scenario: 最近任务栏行为
- **WHEN** 用户停留在「工作台」子标签且存在最近任务
- **THEN** 底部「最近任务」栏展示最近 12 条任务（当前展示的任务置顶），点击卡片只把该任务设为画布当前展示任务、不修改左侧创作表单；点击「查看全部」切换到「历史任务」子标签

#### Scenario: 画布工具栏删除与复制能力边界
- **WHEN** 用户在预览画布点击「删除」
- **THEN** 弹出二次确认后调用 `DELETE /assets/{assetId}` 删除当前展示的那一张**产出图片**记录与磁盘文件（不是参考图，也不删除整个任务），删除后刷新当前任务详情（若该任务已无任何图片则清空画布当前任务展示回到空态）
- **WHEN** 用户点击「复制提示词」或「复制图片」
- **THEN** 在支持 Clipboard API 的环境下复制对应文本/PNG 图片；在 HTTP 非安全上下文等 Clipboard 写入不可用环境下，「复制提示词」降级用 `execCommand('copy')` 复制文本，「复制图片」提示用户当前浏览器环境不支持直接复制图片请使用下载，不静默报错

#### Scenario: 删除进行中任务被拒绝
- **GIVEN** 某任务状态为 `queued` 或 `running`
- **WHEN** 调用删除该任务接口
- **THEN** 返回 HTTP `409`，任务与文件均保留

#### Scenario: 删除已完成或失败任务连带清理图片
- **GIVEN** 某任务状态为 `succeeded` 或 `failed` 且有关联图片文件
- **WHEN** 用户确认删除该任务
- **THEN** 删除任务记录及其名下所有图片磁盘文件（若文件已不存在仍删除记录并返回成功），返回 `200`

#### Scenario: 服务重启恢复中断任务与孤儿文件清理
- **GIVEN** 进程停止前 `jobs.json` 中存在 `queued` 或 `running` 状态的任务，且 `assets/` 下存在未被任何任务引用的孤儿图片文件
- **WHEN** 服务重新启动并加载存储
- **THEN** 这些任务状态被改为 `failed`、`errorMessage` 标记为中断原因，未被引用的孤儿图片文件被删除，已存在磁盘上的模板与已完成任务记录保持可用

### Requirement: 提示词模板持久化与管理
The system SHALL 在「提示词管理」子标签提供「我的模板」的增删改查、收藏、标签与搜索筛选、排序（最近更新 / 使用最多 / 名称）以及 8 套内置精选起步模板的导入；模板 ID MUST 单调递增且删除或损坏恢复后不复用，提交任务携带有效 `templateId` 时后端 MUST 将该模板 `usageCount` 加 1 并更新 `lastUsedAt`。

#### Scenario: 保存模板
- **WHEN** 用户点击「存为模板」填写名称（可留空，默认取提示词前 24 字）与标签（最多 12 个、去重、单个 ≤ 40 字）保存，或直接调用 `POST /api/admin/image-studio/templates`
- **THEN** 后端校验 `prompt` 非空且 ≤ 8000 字、`name` ≤ 100 字后持久化到 `templates.json`（所有 JSON 字段含内部文件结构均为 camelCase）并返回 `{ "template": { ... } }`；保存时同时记录当前的 `model`（含档位后缀）、`size`、`quality`、`outputFormat`、`background`、`style`

#### Scenario: 套用模板到工作台
- **GIVEN** 存在模板 T（含提示词、模型、尺寸、质量、格式、背景、风格）
- **WHEN** 用户在工作台「选择模板」浮层点选 T，或在「提示词管理」点击 T 的「开始创作」
- **THEN** T 的提示词与各生成参数填入左侧创作表单，记录 `selectedTemplateId`，页面处于工作台子标签；随后提交生成时请求携带 `templateId: T.id`，任务创建成功后 T 的 `usageCount` 增加 1

#### Scenario: 模板编辑、复制与删除
- **WHEN** 用户在提示词管理中编辑保存（`PUT`）、复制副本或确认删除某模板
- **THEN** 编辑调用 `PUT /templates/{id}` 并刷新 `updatedAt`；复制创建新 ID 的副本（名称追加「(副本)」，不修改原模板）；删除调用 `DELETE` 接口并移除记录，已生成的历史任务与其图片不受影响

#### Scenario: 导入精选模板
- **WHEN** 用户点击单套精选模板的「存入我的模板」或「一键导入精选模板」
- **THEN** 对应内置模板经模板创建接口保存为「我的模板」并立即出现在列表中

#### Scenario: 重启后模板与历史保留
- **GIVEN** 已保存模板与已完成的历史任务
- **WHEN** 服务重启后用户重新打开生图页
- **THEN** 模板列表与历史任务及对应图片文件均可正常读取展示

### Requirement: 工作台视觉与交互规范对齐
The system SHALL 使生图工作台页面遵循仓库 `DESIGN.md`：使用既有设计令牌与共享原语（`PageHead` 传齐必填 `crumb`、`Card`/`PANEL`、`Button`、`Input`、`Select`、`Badge`、`Dialog`、`Segmented`、`SearchBox`、`Pager`、`ImageLightbox`、`toast`、`confirmDialog`），所有可见文案走 i18n 且 `zh.json` 与 `en.json` 键集合完全对称，在 `>=1024px` 桌面与窄屏移动端均可正常操作。

#### Scenario: 中英文键完整对称
- **WHEN** 对比 `src/i18n/locales/zh.json` 与 `en.json` 的键集合及 `dashboard.navImageGen`
- **THEN** 两边键集合完全一致，切换到英文后页面无硬编码中文残留（用户自己输入的提示词除外）

#### Scenario: 桌面与窄屏布局可用
- **WHEN** 分别在 `1280px` 与 `390px` 宽度视口打开生图工作台
- **THEN** `>=1024px` 下左侧创作设置与右侧预览画布呈左右双栏布局，窄屏下改为上下纵向堆叠且所有按钮与输入框可访问；图标按钮均带 `aria-label`，加载态统一使用 `RefreshCw` 旋转图标

#### Scenario: 主题对比度零回归
- **WHEN** 运行 `pnpm check:contrast`
- **THEN** 审计通过；页面文字与品牌色均使用既有语义 token（文字用 `text-ink` / `text-ink-2` / `text-ink-3` / `text-brand`，品牌底按钮用 `bg-brand text-brand-fg`），不硬编码低对比度 hex 文字色
