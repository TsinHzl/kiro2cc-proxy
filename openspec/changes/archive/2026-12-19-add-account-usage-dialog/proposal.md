# 变更提案：add-account-usage-dialog

## 背景
管理端「账号管理」页目前只能通过行内余额弹窗查看累计 / 今日 / 7 天 / 30 天的汇总数字，或进入该账号的单页明细查看原始记录，缺少一个可切换时间范围、查看趋势、按模型与按 API Key 分解、观察响应质量的「使用详情」弹窗。参考 codex2api 的账号用量弹窗（`AccountUsageModal`），在 kiro2cc-proxy 中提供同定位的账号用量详情弹窗，并复用当前仓库既有的设计令牌、共享原语、日汇总与用量明细数据。

## 目标范围
**在范围内：**
- 后端：在 `src/model/usage/daily.rs` 新增单账号用量统计聚合 `UsageTracker::get_usage_stats_for_credential(credential_id, days)`，产出：区间汇总（请求数、输入/输出/缓存读取 token、费用、credits、creditsSaved、缓存命中率、活跃天数、日均基线）、今日概览、最高费用日、最高请求日、按日历史、按模型聚合、按 API Key 聚合（读取不裁剪的日汇总），以及基于留存明细的质量指标（失败数、客户端取消数、失败率、平均响应、平均首字、P95 响应、流式占比、思考 token 与其占输出 token 比例）。
- 后端：新增 `GET /api/admin/credentials/{id}/usage/stats?days=N` 端点（`days` 缺省 30，`0` 表示全部，非零钳制到 1..=366，非法返回 400）；handler 从 `api_key_manager` 补齐 API Key 名称与脱敏串。
- 前端数据层：`types/api.ts` 类型、`api/credentials.ts` 请求函数、`hooks/use-credentials.ts` 的 `useCredentialUsageStats` hook（60s 自动刷新，随 range 变化重新查询）。
- 前端纯函数与单元测试：`src/lib/account-usage.ts`（区间选项、趋势零填充、模型/Key 指标排序、质量档位、查看日志跳转区间映射）+ `scripts/account-usage.test.mjs`（含 `usageDetail` i18n 键对齐）。
- 前端弹窗：`src/components/account-usage-dialog.tsx`，参考 codex2api 的信息结构但使用本仓库的 Dialog / Button / Segmented / 设计令牌 / `DailyCreditsTrendChart` 实现「概览 / 明细 / 质量」三个 Tab 与「7 天 / 30 天 / 90 天 / 全部」范围切换。
- 入口与跳转：账号表格行操作列新增「使用详情」图标按钮（`BarChart3`）；`credential-list.tsx`、`dashboard.tsx` 传递 `onViewUsage`、挂载弹窗；弹窗顶部「查看日志」跳转到侧栏「使用日志」页并带上该账号筛选与对应区间。
- i18n：`zh.json` / `en.json` 同步新增 `usageDetail` 命名空间。
- 文档：`README.md` / `README.en.md` 的 Admin API 端点表新增 `/api/admin/credentials/:id/usage/stats`。

**不在范围内：**
- 不做「官方统计」Tab（本地没有上游官方结算数据源）。
- 不做重试次数 / compact 占比 / 按用户计费（本地用量记录没有 retry、compact、user 维度字段）。
- 不修改现有余额弹窗、账号详情页、使用日志页的既有行为与布局。
- 不新增外部 crate / npm 依赖（不引入图表库，趋势图复用现有 `DailyCreditsTrendChart`）。
- 不改动 user-ui。

## 技术方案
- **数据源分工**：费用 / token / credits / 请求数 / 活跃天数 / 今日 / 按日历史 / 按模型 / 按 Key 聚合全部读取不裁剪的日汇总（`DailyStore`，键为 `(api_key_id, CST 日期, credential_id, 模型)`，只含正常完成请求）；质量指标（失败率、耗时、首字、流式、思考 token）只能来自留存明细记录（日汇总不存这些字段），按 `credential_id` 与 CST 日期闭区间单次遍历 `UsageRecordStore` 计算。
- **质量指标口径**：失败数 = `outcome == "failed"`，客户端取消 = `outcome == "client_aborted"`，完成样本 = `outcome` 为空；失败率分母 = 完成样本 + 失败 + 客户端取消；平均响应 / P95 取 `duration_ms > 0` 的完成样本（P95 用最近秩法 `ceil(n*0.95)-1`）；平均首字取 `first_token_ms > 0` 的完成样本；流式占比 = `is_stream == true` / 完成样本；思考 token = 完成样本 `thinking_token_count` 求和，其占比分母为日汇总的区间输出 tokens；质量样本仅取 `credential_id` 匹配的留存明细（`None` 旧记录不计入）。
- **端点契约**：`GET /api/admin/credentials/{id}/usage/stats?days=N`，响应 camelCase JSON（字段见 delta spec）；`days=0` 时 `periodDays=0`、`fromDate` 为日汇总中该账号最早日期（无记录时为今日）、`toDate` 恒为今日 CST；`byApiKey` 的 `apiKeyId=0` 代表主密钥，其 `apiKeyName`/`apiKeyMasked` 为 `null`；非主密钥的脱敏串与前端 `formatMaskedApiKey` 同口径（长度 ≤ 14 原样，否则前 7 + `...` + 末 4）。
- **后端遍历方式**：质量聚合在 `UsageRecordStore`（`src/model/usage/mod.rs`）新增按 `credential_id` 的只读索引迭代器（不克隆记录），在 `spawn_blocking` 中持有读锁完成，避免整表复制；新增公开结构在 `src/model/usage/mod.rs` 通过 `pub use daily::{...}` 导出供 admin 层引用。
- **前端实现**：弹窗沿用 `balance-dialog.tsx` 的 glass-pop 容器与 `surface-2` 卡片语言；Tab 与范围切换复用 `Segmented`；趋势图复用 `DailyCreditsTrendChart`（输入按 CST 日期零填充后的 credits 点列；全零或点数 < 2 时由弹窗自行渲染空态文案）；模型分布与按 Key 分解用 DOM 进度条（`bg-track` + `bg-brand`），不引入 recharts；所有数值 `tabular-nums`，费用沿 `usage-log-table.formatCost` 口径（4 位小数），token 沿 `formatCompactToken` / `formatTokenCount` 口径。
- **测试**：后端聚合函数拆为对外 `get_usage_stats_for_credential(credential_id, days)` 与测试/内部可用的 `get_usage_stats_for_credential_at(credential_id, days, now)`（与既有 `get_all_summaries_at` 同模式），测试固定 `now` 与日期，避免 CST 午夜边界抖动；handler 在 `src/admin/api_keys.rs` 现有夹具上验证 days 解析、400、名称补齐；前端纯函数与 i18n 键对齐用 `node --test`。

## 预期影响
- 新增 1 个只读 Admin API 端点，不修改任何既有端点 / 数据结构 / 配置文件。
- 日汇总遍历成本：`DailyKey` 键序以 `api_key_id` 优先，按 `credential_id` 过滤只能对 `DailyStore::map` 做全表 `iter()` 扫描，成本与全站日汇总总行数（所有 Key × 日期 × 账号 × 模型）成正比，而非仅该账号行数；既有 `sum_credential` 也采用同一全表遍历。单次弹窗打开或 60s 轮询触发 1 次 O(总行数) 只读扫描，行数通常与天数、账号数、模型数相关，开销可接受。明细遍历只扫描该账号留存记录（至多受 `MAX_RECORDS_PER_KEY` 约束），单次请求为纯内存遍历，无写盘。
- 账号表格操作列增加 1 个 27px 图标按钮，桌面端列宽保持既有 `COLUMNS` 配置（操作列已有 flex 布局自动容纳）；弹窗仅在打开时请求数据。

## 风险
- **明细裁剪导致质量指标覆盖不全**：明细按 Key / 账号各裁剪至最近 100,000 条，历史很长的账号质量样本可能少于日汇总请求数。应对：质量 Tab 明确标注「基于留存明细记录」及样本数；失败率分母使用完成 + 失败 + 取消的留存样本，口径自洽。
- **全量区间在日汇总稀疏时趋势图不可用**：`DailyCreditsTrendChart` 需要 ≥2 个点；固定范围零填充后点数恒 ≥2，因此空态由弹窗按 `totalRequests === 0` / 全零 / 全部范围 history < 2 判定后自行渲染，不把全零点列传入图表。
- **查看日志按账号筛选与分钟级区间映射**：`7 天` / `30 天` 映射到使用日志页的对应分段；`90 天` 与 `全部` 映射到自定义区间（`全部` 用响应 `fromDate ~ toDate`），与 `DailyStatsPage` 已有自定义区间能力兼容，不改动该页。
- **弹窗在窄屏的布局**：弹窗为居中 Radix Dialog，`sm:max-w-[960px]`，内容区 `overflow-y-auto`；网格在 `sm` 以下折叠为单列，桌面端（>=1024px）严格按参考图两栏 / 三栏布局。
- **日汇总全表扫描**：按账号过滤需遍历全站日汇总（见预期影响）；60s 轮询期间每次扫描为内存只读，与既有 summary 端点同量级，暂不做索引重构。
- **测试时间稳定性**：聚合函数以 `Utc::now()` 取今日与区间边界，测试通过 `_at` 注入固定时间与日期构造数据，避免 CST 午夜前后断言抖动。
- **文档同步范围**：已核对 `docs/使用指南.md` 与 Admin 内置文档页（`web-ui/admin-ui/src/components/docs/*.ts`），两处均无 Admin API 端点表，不改；仅 `README.md` / `README.en.md` 的端点表补一行。
