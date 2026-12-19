# 规范增量：cache 模块 + token 估算 + contextUsage 本地化

## 新增需求

### 需求：指纹追踪命中计算

#### 场景：相同前缀二次请求命中
- **WHEN** 同一 `credential_id` 在 `fingerprintTtl5m` 秒内发起两次请求，且第二次请求的 system + messages 是第一次的完整前缀
- **THEN** 第二次请求 message_delta 终值 usage 满足 `cache_read_input_tokens > 0` 且 `cache_read_input_tokens ≤ floor(0.85 × total_input_tokens)`
- **AND** `input_tokens + cache_read_input_tokens + cache_creation_input_tokens == total_input_tokens`

#### 场景：完全不同请求首次进入
- **WHEN** 同一 `credential_id` 发起一个前缀与现有断点表零重叠的新请求
- **THEN** usage 满足 `cache_read_input_tokens == 0`，且 `cache_creation_input_tokens > 0`，且 `input_tokens == total_input_tokens - cache_creation_input_tokens`

#### 场景：完全相等的二次请求
- **WHEN** 同一 `credential_id` 连续发起两次完全相同的请求（system + messages 字字相同）
- **THEN** 第二次请求 `cache_read_input_tokens` 接近 total_input 且 `≤ 0.85 × total_input`
- **AND** `cache_creation_input_tokens == 0`
- **AND** `input_tokens == total_input - cache_read_input_tokens`

#### 场景：部分前缀命中
- **WHEN** 第二次请求与第一次请求的 system 一致，但 messages 从第二条起内容不同
- **THEN** `cache_read_input_tokens` 约等于 system 段的 cumulative_tokens（误差 ≤ 1 个 token，源于估算单字符权重精度）
- **AND** `cache_creation_input_tokens` 等于第二次请求 messages 部分的 token 数

#### 场景：TTL 过期淘汰
- **WHEN** 一个断点的 `last_hit_at` 距今超过 `fingerprintTtl5m` 秒，调用 `evict_expired()` 后
- **THEN** 该断点不再参与后续命中比对
- **AND** 下一次相同前缀的请求被视为首次请求（cache_read = 0）

#### 场景：命中刷新 TTL
- **WHEN** 一个断点在 `last_hit_at + fingerprintTtl5m` 之前被命中
- **THEN** 该断点的 `last_hit_at` 更新为当前时刻，过期时刻顺延

#### 场景：LRU 淘汰
- **WHEN** 单账号断点数量达到 `fingerprintMaxBreakpointsPerAccount` 上限，又有新的不同前缀请求进入
- **THEN** 最早 `last_hit_at` 的断点被移除
- **AND** 新断点被加入表中

#### 场景：tool_use input 改变不命中
- **WHEN** 两次请求 system + messages 文本相同，但其中一个 message 含 `tool_use` 块且 `input` 字段值不同
- **THEN** 第二次请求在该 tool_use 所在 message 处中断匹配
- **AND** `cache_read_input_tokens` 仅反映前 N-1 个消息的累积值

#### 场景：image source.data 改变不命中
- **WHEN** 两次请求文本相同，但其中一个 message 含 `image` 块且 `source.data` 不同
- **THEN** 第二次请求在该 image 所在 message 处中断匹配

#### 场景：账号隔离
- **WHEN** 账号 A 发起请求建立断点；账号 B 发起完全相同的请求
- **THEN** 账号 B 的 `cache_read_input_tokens == 0`（视为首次）

#### 场景：截断不变性
- **WHEN** 任意一层降级产生 `PromptCacheUsage` 后
- **THEN** `cache_read + cache_creation ≤ total_input`
- **AND** `input_tokens >= 0`
- **AND** 当 `cache_read + cache_creation > total_input` 时优先保留 `cache_read`，截断 `cache_creation`

### 需求：ephemeral TTL 拆分输出

#### 场景：默认配置仅 5m
- **WHEN** `ephemeral1hRatio == 0.0` 且产生 `cache_creation_input_tokens > 0` 的请求
- **THEN** usage 输出的 `cache_creation.ephemeral_5m_input_tokens == cache_creation_input_tokens`
- **AND** `cache_creation.ephemeral_1h_input_tokens == 0`

#### 场景：1h 比例非零（确定性分配）
- **WHEN** `ephemeral1hRatio == 0.3` 且产生 `cache_creation_input_tokens == 100` 的请求
- **THEN** `ephemeral_1h_input_tokens == floor(100 × 0.3 + 0.5) == 30`
- **AND** `ephemeral_5m_input_tokens == 70`
- **AND** `ephemeral_5m + ephemeral_1h == 100`

#### 场景：1h 比例 100%
- **WHEN** `ephemeral1hRatio == 1.0` 且产生 `cache_creation_input_tokens == 100` 的请求
- **THEN** `ephemeral_1h_input_tokens == 100`
- **AND** `ephemeral_5m_input_tokens == 0`

#### 场景：缺失 cache_creation 时字段仍存在
- **WHEN** 一次请求的 `cache_creation_input_tokens == 0`（完全 cache_read 命中或 uncached）
- **THEN** usage 输出仍包含 `cache_creation` 嵌套对象，`ephemeral_5m_input_tokens == 0` 且 `ephemeral_1h_input_tokens == 0`

#### 场景：message_start 早期上报
- **WHEN** 流式响应处于 message_start 阶段（credential_id 尚未确定）
- **THEN** usage 中 `cache_creation_input_tokens` 为 `from_ratio_config` 早期粗估值
- **AND** `ephemeral_5m_input_tokens == cache_creation_input_tokens`
- **AND** `ephemeral_1h_input_tokens == 0`
- **AND** message_delta 阶段最终值可能与 message_start 不同（下游应以 message_delta 为准）

### 需求：字符估算精细化

#### 场景：纯 ASCII 字母文本
- **WHEN** 输入 1000 个连续 ASCII 字母字符
- **THEN** `count_tokens` 返回值落在 `[200, 240]`（`ceil(1000/4.5) = 223`）

#### 场景：纯数字文本
- **WHEN** 输入 1000 个连续数字字符（'0'-'9'）
- **THEN** `count_tokens` 返回值落在 `[480, 520]`（`ceil(1000/2.0) = 500`）

#### 场景：纯 ASCII 符号
- **WHEN** 输入 100 个连续符号字符（如 `'!'`）
- **THEN** `count_tokens` 返回值落在 `[60, 80]`（`ceil(100/1.5) = 67`）

#### 场景：纯 CJK 文本
- **WHEN** 输入 1000 个连续中文字符
- **THEN** `count_tokens` 返回值落在 `[660, 700]`（`ceil(1000/1.5) = 667`）

#### 场景：空字符串与极短输入
- **WHEN** 输入 `""` 或单个字符
- **THEN** `count_tokens` 至少返回 `1`

#### 场景：混合字符
- **WHEN** 输入包含 10 字母 + 5 数字 + 3 符号 + 2 CJK 字符
- **THEN** `count_tokens` 返回值等于 `ceil(10/4.5 + 5/2.0 + 3/1.5 + 2/1.5) = ceil(2.22 + 2.5 + 2.0 + 1.33) = ceil(8.05) = 9`

### 需求：contextUsage 本地化

#### 场景：所有模型窗口统一为 1M
- **WHEN** 调用 `context_window_for_model(model)` 传入任意模型名（含 `claude-haiku-4-5`、`claude-sonnet-4-5`、`claude-opus-4-8`、`unknown-model` 等）
- **THEN** 返回值始终为 `1_000_000`

#### 场景：弃用 Kiro contextUsage 反算
- **WHEN** Kiro `Event::ContextUsage` 上报 `contextUsagePercentage == 50.0`
- **THEN** 代理不再设置 `context_input_tokens = Some(500_000)`
- **AND** `final_input_tokens` 仍由 `metering.inputTokens` 真值（如有）或本地 `count_all_tokens` 估算给出

#### 场景：contextUsage 触发 stop_reason 兜底保留
- **WHEN** Kiro `Event::ContextUsage` 上报 `contextUsagePercentage == 100.0`
- **THEN** `stop_reason` 设置为 `model_context_window_exceeded`（与原行为一致）

#### 场景：本地估算不触发 stop_reason（Issue #59）
- **WHEN** 本地 `count_all_tokens` 估算结果 ≥ `1_000_000`，且上游正常完成响应
- **THEN** `stop_reason` 保持原值（如 `end_turn`），不得改写为 `model_context_window_exceeded`
- **AND** 真正超窗由上游 `CONTENT_LENGTH_EXCEEDS_THRESHOLD` 拒绝并映射为 400 `prompt is too long`

#### 场景：final_input_tokens 来源优先级
- **WHEN** metering 提供 `inputTokens` 真值
- **THEN** `final_input_tokens == metering.inputTokens`

- **WHEN** metering 缺失 `inputTokens`
- **THEN** `final_input_tokens == count_all_tokens(system, messages, tools)`
- **AND** 不再依赖 `Event::ContextUsage` 反算

#### 场景：final_input_tokens 不依赖 credential_id
- **WHEN** 多账号故障转移场景下 provider 在 credential A 上失败、credential B 上成功
- **THEN** `final_input_tokens` 来源（metering / 本地估算）不受 credential 切换影响
- **AND** 仅 fingerprint 表写入归属到实际成功的 credential B

### 需求：降级链优先级

#### 场景：metering 真值齐全
- **WHEN** Kiro `meteringEvent` 同时含 `cache_read_input_tokens` 与 `cache_creation_input_tokens`
- **THEN** 最终 usage 直接采用 metering 真值，不调用其他三层

#### 场景：metering 缺失但 credits 反推成功
- **WHEN** metering 字段缺失，且 `infer_cache_read_tokens` 返回 `Some(read)`
- **THEN** usage 中 `cache_read_input_tokens == read`，`cache_creation_input_tokens == 0`
- **AND** 不再调用 `FingerprintTracker`

#### 场景：credits 反推失败但指纹追踪可用
- **WHEN** metering 缺失，`infer_cache_read_tokens` 返回 `None`，且 `tracker.compute(credential_id, ...)` 返回 `Some`
- **THEN** usage 采用指纹追踪结果，`cache_creation_input_tokens` 可能 > 0

#### 场景：全部失败兜底
- **WHEN** metering 缺失，credits 反推失败，且 `fingerprintEnabled == false` 或 tracker 表为空
- **THEN** usage 采用 `PromptCacheUsage::from_ratio_config` 三角分布模拟（保持现有行为）

#### 场景：fingerprint 写入仅在 credential_id 已确定后
- **WHEN** provider 返回 `(_, Some(credential_id))`
- **THEN** 调用 `tracker.update(credential_id, profile, total_input)` 写入新断点

- **WHEN** provider 返回 `(_, None)`（所有重试失败）
- **THEN** 不调用 `tracker.update`

### 需求：配置项兼容性

#### 场景：禁用指纹回退到现行行为
- **WHEN** 配置 `cacheSimulation.fingerprintEnabled == false`
- **THEN** 系统行为与变更前一致（除 contextUsage 本地化与字符估算公式变更外）：metering 缺失 + credits 反推失败时直接走 `from_ratio_config`
- **AND** 后台 evict 任务不执行实际清理操作

#### 场景：环境变量覆盖
- **WHEN** 启动时设置 `CACHE_SIMULATION_FINGERPRINT_ENABLED=false`
- **THEN** 运行时配置 `fingerprintEnabled == false`，行为如上一场景

#### 场景：嵌套环境变量覆盖
- **WHEN** 启动时设置 `CACHE_SIMULATION_FINGERPRINT_TTL_5M=600`
- **THEN** 运行时 `fingerprintTtl5m == 600`

### Requirement: 基于 creditsUsed 与静态前缀上界的缓存读取混合校准
系统 SHALL 在收到 Kiro 上游 `meteringEvent`（经 AWS Event Stream 二进制帧 CRC32 校验解码，`usage` 字段为 `f64` 类型的 `creditsUsed`，且 `cache_read_input_tokens` / `cache_creation_input_tokens` 为 `null`）时，对全部 Claude 模型在 `final_input_tokens >= 4096` 条件下按 `0.90` 缓存节省率反推缓存读取 token 数，并以静态前缀估算 `prefix_estimated_tokens` 作为上界进行混合校准；`/v1/messages` 与 `/cc/v1/messages` 两端点行为一致（仅 `/cc/v1/messages` 额外带 300s 流式全局 deadline），且在多账号 priority / balanced 负载均衡与故障转移（单凭据最多 3 次、单请求最多 9 次重试）下仅基于最终成功响应的 `meteringEvent` 计算。

#### Scenario: Haiku 5.5 常态档（<= 100K）缓存命中与部分失效校准
- **GIVEN** 请求模型为 `claude-haiku-5-5`，`final_input_tokens == 53776`（`<= 100_000`），静态前缀估算 `prefix_estimated_tokens == 53650`（`prefix_cached == true`），计费输出 token（含 thinking）为 `346`
- **WHEN** 上游返回 `meteringEvent.usage == 0.06617`（对应上游仅部分前缀命中），且未透传 `cache_read_input_tokens`
- **THEN** 系统按常态档费率（`r_miss = 1.6978`, `r_out = 19.1873`）反推并取 `min(prefix_estimated_tokens, inferred_read)`，最终结算 `cache_read_input_tokens` 落在 `[20000, 22500]` 区间（约 `38%~41%` 命中率），替代未下修的 `53650`
- **AND** `UsageTracker` 落库记录与非流式 JSON `usage` 采用该校准值；流式 `message_delta` 仍为静态口径，与 `message_start` 一致

#### Scenario: 隐藏 thinking 仍参与非流式计费反推
- **WHEN** 账号关闭 thinking，响应内容中的 thinking 块被剔除
- **THEN** 反推计费输出包含剔除前 thinking token，响应不包含隐藏块，落库 thinking 观测字段仍仅统计存留块
- **AND** `outputTokensIncludeThinking` 的原有展示口径不变

#### Scenario: web_search 多轮桥接回退静态前缀
- **WHEN** 请求成功接入 web_search 续流，导致输出累计多轮而 credits 仅保留末轮
- **THEN** 前缀分支停用 credits 反推，取 `min(prefix_estimated_tokens, final_input_tokens)`
- **AND** metering 缓存真值与断点账本优先级、原有 credits 落库口径不变

#### Scenario: OpenAI 兼容端点继承 usage
- **WHEN** Anthropic 响应经 `/v1/chat/completions` 或 `/v1/responses` 兼容层转换
- **THEN** 缓存读取分别映射到 `prompt_tokens_details.cached_tokens` 或 `input_tokens_details.cached_tokens`，OpenAI 层不额外缩放
- **AND** 非流式继承校准展示值，流式继承静态 `message_delta` 展示值；Chat 流式遵循 `stream_options.include_usage`

#### Scenario: 流式 message_delta 与落库口径分离
- **GIVEN** 流式请求已收到 `meteringEvent`，且 `prefix_estimated_tokens > 0`
- **WHEN** 生成末尾 `message_delta` 并写入 `UsageTracker`
- **THEN** `message_delta` 的 `usage.cache_read_input_tokens` 等于 `message_start` 同口径的静态值 `min(prefix_estimated_tokens, final_input_tokens)`（经 `scale_for_client` 展示缩放）
- **AND** `UsageTracker` 落库的 `cache_read_input_tokens` 采用 `creditsUsed` 校准值

#### Scenario: Haiku 5.5 长上下文档（> 100K）全量未命中与半截命中校准
- **GIVEN** 请求模型为 `claude-haiku-5-5`，`final_input_tokens == 122222`（`> 100_000`），静态前缀估算 `prefix_estimated_tokens == 121100`（`prefix_cached == true`），计费输出 token（含 thinking）为 `857`
- **WHEN** 上游返回 `meteringEvent.usage == 0.70897`
- **THEN** 系统按长上下文档费率（`r_miss = 6.7830`, `r_out = 93.9200`）反推并下修 `cache_read_input_tokens` 至 `[30000, 35000]` 区间（约 `25%~28%` 命中率）
- **AND** 当同规模请求返回全价 `meteringEvent.usage >= 0.86` 时，校准后 `cache_read_input_tokens == 0`

#### Scenario: Sonnet / Opus / Haiku 4.5 模型按定价与 k_ref 派生费率校准
- **GIVEN** 请求模型属于其余 Claude 系列（如 `claude-sonnet-4-6`、`claude-opus-4-6`、`claude-opus-5-5`、`claude-haiku-4-5`），`final_input_tokens >= 4096` 且 `prefix_estimated_tokens > 0`
- **WHEN** 上游返回 `meteringEvent.usage` 高于或等于无缓存基准输入加输出费用（代表上游缓存已过期或跨实例全量 miss）
- **THEN** 系统按 `get_model_pricing(model) × get_k_ref(model)` 派生的 `(r_miss, r_out)` 反推出 `inferred_read == 0`，最终结算 `cache_read_input_tokens == 0`
- **AND** 当上游正常命中缓存使 `inferred_read >= prefix_estimated_tokens` 时，受上界约束最终结算 `cache_read_input_tokens == prefix_estimated_tokens`

#### Scenario: 首轮或 history[0] 重置门控优先（prefix_cached 为 false）
- **GIVEN** 新会话首条消息、单条消息重发或 `history[0]` 首次出现/漂移重置导致 `prefix_estimated_tokens == 0`
- **WHEN** 请求完成结算（无论 `meteringEvent.usage` 取何值）
- **THEN** 最终结算 `cache_read_input_tokens == 0`

#### Scenario: 短输入请求（< 4096 tokens）跳过反推
- **GIVEN** 请求 `final_input_tokens < 4096`（如 `input_tokens == 500` 的短对话或标题生成请求），`prefix_estimated_tokens == 300`
- **WHEN** 上游返回任意 `meteringEvent.usage`
- **THEN** 系统跳过 `creditsUsed` 反推，保持 `cache_read_input_tokens == 300`

#### Scenario: 非 Claude 模型与无 meteringEvent 回退静态估算
- **GIVEN** 请求模型为非 Claude 模型（如 `gpt-5.6-luna`、`deepseek-3.2`、`qwen3-coder-next`）或上游未返回 `meteringEvent`
- **WHEN** 请求完成结算
- **THEN** 系统跳过 `creditsUsed` 反推，保持 `cache_read_input_tokens == min(prefix_estimated_tokens, final_input_tokens)`

#### Scenario: 无效 credits 回退静态估算
- **WHEN** `creditsUsed` 缺失、为非有限值或不大于零
- **THEN** 前缀分支跳过反推，保持 `cache_read_input_tokens == min(prefix_estimated_tokens, final_input_tokens)`
- **AND** 不改变 metering 缓存真值与断点账本的优先级

#### Scenario: 流式 message_start 与开启 promptCacheAccounting 的优先级约束
- **GIVEN** 流式请求正在生成初始 `message_start` 事件，或实例已开启 `promptCacheAccounting`（`cache_accounting` 为 `Some`）
- **WHEN** 派生上报的 `usage` 字段
- **THEN** `message_start` 阶段因尚未收到 `meteringEvent` 仍使用静态前缀估算值
- **AND** 当 `cache_accounting` 为 `Some` 且上游未直接透传 `cache_read_input_tokens` 时，系统优先使用 `CacheAccounting::usage_for` 的断点模拟结果，不被 `creditsUsed` 反推覆盖

## 修改需求

### 需求：PromptCacheUsage 结构扩展
- 新增字段 `cache_creation_5m_input_tokens: i32` 与 `cache_creation_1h_input_tokens: i32`
- 不变性：`cache_creation_5m + cache_creation_1h == cache_creation_input_tokens`
- 现有方法 `total_input_tokens / scale_to / uncached / from_ratios / from_ratio_config` 行为保持兼容（新字段默认 0 或按 `ephemeral1hRatio` 拆分填充）
- 新增 `clamp_to_total(total_input: i32) -> Self` 强制截断方法（保证降级链不变性）

### 需求：UsageRecord 结构扩展（向后兼容）
- 新增 `cache_creation_5m_input_tokens: i32` 与 `cache_creation_1h_input_tokens: i32`（serde default = 0）
- 旧数据反序列化不破坏
- Admin UI 当前不展示新字段（后续变更）

### 需求：context_window_for_model 简化
- 函数始终返回 `1_000_000`
- 删除 200K 兜底分支
- 模块文档注释更新："所有模型按 Anthropic 公开 1M 窗口；如需差异化窗口可恢复 match 分支"
