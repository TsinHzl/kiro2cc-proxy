# admin-account-usage Specification

## Purpose

为 admin-ui「账号管理」页提供单账号用量详情弹窗（概览 / 明细 / 质量）及对应的只读聚合端点，让管理员按时间范围查看单个账号的用量趋势、模型分布、API Key 分解与响应质量。

## Requirements

### Requirement: 单账号用量统计端点

The system SHALL 提供 `GET /api/admin/credentials/{id}/usage/stats?days=N` 只读端点，返回指定账号在 CST（UTC+8）最近 N 天（含今日）或全部留存日期内的用量聚合，响应为 camelCase JSON。

#### Scenario: 默认区间
- **WHEN** 客户端请求 `GET /api/admin/credentials/7/usage/stats` 且未传 `days`
- **THEN** 服务按 `days=30` 聚合，响应 `periodDays` 为 30，`fromDate` 为今日减 29 天的 CST 日期，`toDate` 为今日 CST 日期

#### Scenario: 全部区间
- **WHEN** 客户端请求 `?days=0`
- **THEN** 不按日期下限过滤（仅排除晚于今日的日期），`periodDays` 为 0，`fromDate` 取该账号日汇总与留存明细两种数据源中最早的 CST 日期（无任何记录时为今日），`toDate` 恒为今日 CST 日期

#### Scenario: days 默认、全部、钳制与非法值
- **WHEN** 客户端未传 `days`，或传 `days=0` / `days=1` / `days=366` / `days=999` / `days=-1` / `days=abc`
- **THEN** 未传按 `days=30`（`periodDays=30`）；`days=0` 进入全部区间（`periodDays=0`）；`days=1` 与 `days=366` 按原值；`days=999` 被钳制为 366（`periodDays=366`，`fromDate` 按 366 天计算）；`days=-1` 与 `days=abc` 返回 400 与明确错误信息（`days 须为非负整数`）

#### Scenario: 用量追踪未启用
- **WHEN** 服务未启用用量追踪器
- **THEN** 返回 503 与错误响应（与既有账号用量端点一致）

#### Scenario: 响应字段完整
- **WHEN** 端点成功返回
- **THEN** 响应包含 `credentialId`、`periodDays`、`fromDate`、`toDate`、`activeDays`、`totalRequests`、`totalInputTokens`、`totalOutputTokens`、`totalCacheReadTokens`、`totalCredits`、`totalCreditsSaved`、`cacheHitRate`、`avgDailyRequests`、`avgDailyTokens`、`avgDailyCredits`、`today`、`highestCreditsDay`、`highestRequestDay`、`history[]`、`models[]`、`byApiKey[]` 与 `quality` 对象
- **AND** `today` 结构为 `{date, requests, inputTokens, outputTokens, credits}`；`highestCreditsDay` 与 `highestRequestDay` 为 `{date, requests, credits}` 或 `null`；`history[]` 每项为 `{date, requests, inputTokens, outputTokens, cacheReadTokens, credits, creditsSaved}`；`models[]` 每项为 `{model, requests, inputTokens, outputTokens, cacheReadTokens, credits, creditsSaved}`；`byApiKey[]` 每项为 `{apiKeyId, apiKeyName, apiKeyMasked, requests, inputTokens, outputTokens, credits}`（`apiKeyName`/`apiKeyMasked` 为可空字符串，`apiKeyId=0` 时为 `null`）
- **AND** `quality` 对象含 `completedRequests`、`failedRequests`、`clientAbortedRequests`、`errorRate`、`avgDurationMs`、`avgFirstTokenMs`、`p95DurationMs`、`durationSamples`、`firstTokenSamples`、`streamRequests`、`streamRate`、`thinkingTokens`、`thinkingTokenRate`（均为数值，样本不足时为 0）

#### Scenario: 区间内无记录
- **WHEN** 账号在所选区间没有任何记录
- **THEN** 返回零值汇总（各数值为 0、`history`/`models`/`byApiKey` 为空数组、`highestCreditsDay`/`highestRequestDay` 为 null），不报错

### Requirement: 用量聚合口径

The system SHALL 按下述口径聚合：Credits / token / 请求数 / 活跃天数 / 今日 / 最高日 / 历史 / 模型 / 按 Key 读不裁剪的日汇总（仅正常完成请求）；质量指标读留存明细记录（按 `credential_id` 与 CST 日期闭区间过滤）。

#### Scenario: 活跃天数与日均基线
- **WHEN** 区间内该账号在 3 个 CST 日期有请求，总请求 30、总输入 token 2000、总输出 token 1000、总 Credits 3.5
- **THEN** `activeDays` 为 3，`avgDailyRequests` 为 10，`avgDailyTokens` 为 1000（分子为 `totalInputTokens + totalOutputTokens`，不另计 `totalCacheReadTokens`，因 `totalInputTokens` 已含 cache 命中部分），`avgDailyCredits` 为总 Credits / 活跃天数（日均按实际活跃天数计算）

#### Scenario: 缓存命中率
- **WHEN** 区间总输入 token 为 1000、总缓存读取 token 为 250
- **THEN** `cacheHitRate` 为 25.0；总输入为 0 时为 0

#### Scenario: 最高 Credits 日与最高请求日
- **WHEN** 区间内存在多天记录
- **THEN** `highestCreditsDay` 为 Credits 最高的日期（Credits 并列取请求数更多者，请求数也并列取更早日期），`highestRequestDay` 为请求数最多的日期（请求数并列取 Credits 更高者，Credits 也并列取更早日期）

#### Scenario: 历史按日期升序
- **WHEN** 区间内有多天记录
- **THEN** `history` 仅含请求数大于 0 的 CST 日期，按日期升序排列，每项含 `date`、`requests`、`inputTokens`、`outputTokens`、`cacheReadTokens`、`credits`、`creditsSaved`

#### Scenario: 按模型与按 Key 聚合
- **WHEN** 区间内多个模型、多个 API Key 产生记录
- **THEN** `models` 每项含 `model`、`requests`、`inputTokens`、`outputTokens`、`cacheReadTokens`、`credits`、`creditsSaved`，模型名按请求路由 `map_model` 的同一口径归一为上游模型 ID（如 `claude-haiku-4-5` 与 `claude-haiku-4.5` 合并为 `claude-haiku-4.5`，`claude-sonnet-4-5-20250929` 与 `claude-sonnet-4.5` 合并为 `claude-sonnet-4.5`），按 credits 降序、模型名升序；`byApiKey` 每项含 `apiKeyId`、`apiKeyName`、`apiKeyMasked`、`requests`、`inputTokens`、`outputTokens`、`credits`，按请求数降序、`apiKeyId` 升序，`apiKeyId=0` 表示主密钥

#### Scenario: API Key 名称与脱敏补齐
- **WHEN** 端点所在的 AdminState 启用了 API Key 管理器且记录中出现某个大于 0 的 `api_key_id`
- **THEN** 响应该项的 `apiKeyName` 为该 Key 名称，`apiKeyMasked` 为脱敏串：Key 长度 > 14 时保留前 7 位 + `...` + 末 4 位；长度 ≤ 14 时一律返回 `****`（不原样展示短 Key，避免泄露有效密钥）
- **AND** `apiKeyId=0`（主密钥）或 `apiKeyId > 0` 但该 Key 已删除 / `api_key_manager` 未启用导致查不到名称时，`apiKeyName` 与 `apiKeyMasked` 均为 `null`；`apiKeyId=0` 前端显示「主密钥」，`apiKeyId > 0` 且无名称时前端回退显示 `Key #<id>`

#### Scenario: 质量指标口径
- **WHEN** 留存明细中存在完成、失败（`outcome=failed`）与客户端取消（`outcome=client_aborted`）记录
- **THEN** 质量样本仅取 `credential_id` 等于目标账号且在 CST 区间内的留存明细（`credential_id` 为 `None` 的旧记录不计入；全部区间无日期下限，仅排除晚于今日的记录）；`completedRequests` 为 `outcome` 为空的记录数，`failedRequests` 与 `clientAbortedRequests` 按 outcome 计数，`errorRate = failedRequests / (completedRequests + failedRequests + clientAbortedRequests) * 100`（分母为 0 时取 0）；`avgDurationMs` 与 `p95DurationMs` 取完成记录中 `duration_ms > 0` 的样本（P95 为最近秩法第 `ceil(n*0.95)` 个值的升序结果），`durationSamples` 为其样本数；`avgFirstTokenMs` 取完成记录中 `first_token_ms > 0` 的样本，`firstTokenSamples` 为其样本数；`streamRequests` 为完成记录中 `is_stream=true` 的条数，`streamRate = streamRequests / completedRequests * 100`；`thinkingTokens` 为完成记录 `thinking_token_count` 之和（缺失按 0），`thinkingTokenRate = thinkingTokens / 同一批区间内完成记录的输出 token 之和 * 100`（分子分母取自同一批明细样本，分母为 0 时取 0）

### Requirement: 账号行新增使用详情入口

The system SHALL 在 admin-ui 账号管理表格的每一行操作列新增「使用详情」图标按钮，点击后打开该账号的用量详情弹窗。

#### Scenario: 操作列按钮
- **WHEN** 用户查看账号管理表格
- **THEN** 每行操作列在 thinking adaptive 开关与余额图标之间显示 `BarChart3` 图标按钮，悬停提示与 `aria-label` 为「使用详情」（英文 Usage Details）

#### Scenario: 打开弹窗
- **WHEN** 用户点击某账号行的「使用详情」按钮
- **THEN** 打开标题为「使用详情 — <账号显示名>」的居中弹窗，默认选中「概览」Tab 与「30 天」范围，并请求该账号 `days=30` 的用量统计

#### Scenario: 切换账号隔离状态
- **WHEN** 用户关闭弹窗后点击另一个账号的「使用详情」
- **THEN** 弹窗重新挂载，Tab 与范围恢复默认，不残留上一个账号的数据

### Requirement: 用量详情弹窗结构与 Tab

The system SHALL 在弹窗内提供顶部账号信息（显示名、范围说明、账号状态徽章、「查看日志」按钮）、Tab 切换（概览 / 明细 / 质量）与范围切换（7 天 / 30 天 / 90 天 / 全部）；范围切换后按对应 `days`（7 / 30 / 90 / 0）重新请求统计。

#### Scenario: 概览 Tab 内容
- **WHEN** 弹窗打开并处于概览 Tab
- **THEN** 展示区间总 Credits 大数卡片、总请求 / 总 Token / 平均响应三张紧凑指标卡、积分消耗趋势图（基于历史零填充的 credits 点列）、今日概览卡片（请求 / Token / 今日 Credits）、日均基线卡片（日均 Credits / 日均请求 / 活跃天数）、以及最高 Credits 日 / 最高请求日 / 最高模型三张摘要卡；最高模型按请求数最高（并列取 credits 更高者）

#### Scenario: 明细 Tab 内容
- **WHEN** 用户切换到明细 Tab
- **THEN** 展示模型分布卡片（请求 / Token / Credits 指标切换、总计徽标、按所选指标降序的模型列表及占比进度条）、Token 构成卡片（输入 / 输出 / 缓存读取 / 思考 tokens 进度条）、按 Key 分解卡片（请求 / Token / Credits 指标切换、Key 名称与脱敏徽章、占比进度条，无记录时显示空态）、以及活跃天数 / 日均 Token / 缓存命中率 / 平均响应四张 KPI 卡

#### Scenario: 质量 Tab 内容
- **WHEN** 用户切换到质量 Tab
- **THEN** 展示失败率（附 `failedRequests / (completedRequests + failedRequests + clientAbortedRequests)` 口径）、平均首字（附样本数）、P95 响应（附 duration 样本数）、平均响应、流式占比（附 `streamRequests / completedRequests`）、思考 Token 占比（附 thinkingTokens 数值）六张卡片，并包含质量指标基于留存明细记录的说明
- **AND** 质量卡片的语义档位按以下阈值着色：失败率 ≥ 10% 为 danger、≥ 3% 为 warn、其余为 ok；平均首字 ≥ 5000ms 为 danger、≥ 2000ms 为 warn、其余为中性；P95 响应 ≥ 30000ms 为 danger、≥ 10000ms 为 warn、其余为中性；流式占比与思考 Token 占比为中性；样本数为 0 时一律中性且数值显示 `–`

#### Scenario: 加载、错误与空数据
- **WHEN** 统计请求进行中、失败或区间内无记录
- **THEN** 首次加载显示加载态；失败显示错误信息与重试按钮；区间内无任何请求时各数值显示 0 / 空态，不报错
- **AND** 趋势图空态由弹窗自行判定：`totalRequests === 0` 或固定范围零填充后全为零，或全部范围 `history` 少于 2 个点时，趋势图区域显示空态文案（不把零填充后的全零点列传入图表）

#### Scenario: 数据自动刷新
- **WHEN** 弹窗保持打开超过 60 秒
- **THEN** 用量统计查询随既有 60s 轮询刷新

### Requirement: 使用详情跳转使用日志

The system SHALL 在弹窗顶部提供「查看日志」按钮，点击后关闭弹窗并跳转到侧栏「使用日志」页，自动带上该账号筛选与与当前范围对应的区间。

#### Scenario: 7 天与 30 天范围映射
- **WHEN** 当前范围为 7 天或 30 天时点击「查看日志」
- **THEN** 使用日志页筛选账号为该账号，区间分别为「7 天」或「30 天」分段，API Key 筛选清空

#### Scenario: 90 天与全部范围映射
- **WHEN** 当前范围为 90 天或全部时点击「查看日志」
- **THEN** 使用日志页筛选账号为该账号，区间切换为自定义区间：90 天为最近 90 天 CST 闭区间，全部为当前统计响应的 `fromDate ~ toDate`

### Requirement: 用量详情 i18n 与前端纯函数测试

The system SHALL 将弹窗全部文案放在 `usageDetail` 命名空间并保持 zh / en 词典键一致，且为区间选项、趋势零填充、指标取值与排序、查看日志区间映射等纯函数提供 `node --test` 单元测试。

#### Scenario: 中英文键对齐
- **WHEN** 运行 admin-ui 测试
- **THEN** `usageDetail` 命名空间的 zh / en 键集合一致且每个值非空字符串

#### Scenario: 纯函数测试
- **WHEN** 运行 `scripts/account-usage.test.mjs`
- **THEN** 覆盖区间选项与 days 映射、趋势按 CST 日期零填充、模型/Key 指标取值与降序排序（并列规则）、质量档位阈值与查看日志范围映射的断言全部通过
