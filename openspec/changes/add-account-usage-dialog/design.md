## 上下文
kiro2cc-proxy 的用量数据分两层：`UsageTracker::daily`（`DailyStore`，键 `(api_key_id, CST 日期, credential_id, 模型)`，按 `DayTotals` 累加请求数 / 输入输出 token / 缓存读取 token / 费用 / credits / creditsSaved，只收正常完成请求，不裁剪）与 `UsageTracker::records`（`UsageRecordStore`，请求明细，含耗时、首字延迟、流式标记、thinking token、`outcome`/`error_message` 等字段，受 `MAX_RECORDS_PER_KEY` 裁剪）。现有 admin 端只有单账号的 summary / today / 7days / 30days 四个标量汇总接口与分页明细接口，没有区间内按日 / 按模型 / 按 Key 分解与质量指标。

codex2api 的 `AccountUsageModal` 是参考对象：顶部账号信息 + Tab（概览 / 明细 / 质量 / 官方统计）+ 范围切换（7 / 30 / 90 / 全部），概览展示总费用、总请求 / Token / 平均响应、趋势、今日概览、日均基线、最高费用日 / 最高请求日 / 最高模型；明细展示模型分布、Token 构成、按 Key 分解与底部 KPI；质量展示失败率、首字、P95、流式占比等。其数据来自 SQL 明细表和官方账单，本地没有官方统计链路，也没有 retry / compact / user 计费字段。

## 目标 / 非目标
- **目标**：
  1. 一个只读聚合端点 `GET /api/admin/credentials/{id}/usage/stats?days=N`，返回单账号在 CST 区间内的完整统计结构（区间汇总、今日、最高日、历史、模型、Key、质量）。
  2. 一个 admin-ui 弹窗 `AccountUsageDialog`：概览 / 明细 / 质量三个 Tab + 7/30/90/全部范围切换，视觉与交互遵循本仓库 DESIGN.md 令牌与共享原语。
  3. 从账号行操作列直接打开，并能一键跳到使用日志页并按该账号与对应区间筛选。
- **非目标**：
  1. 不引入 recharts 等图表库；不做环形图（用本地进度条列表替代）。
  2. 不做官方统计 Tab、不做重试/compact/用户维度指标。
  3. 不改动既有 summary / today / 7days / 30days / records 端点及其调用方（余额弹窗、账号详情页）。
  4. 不在日汇总中新增字段或迁移落盘格式。

## 决策
1. **数据源分工：日汇总做统计，留存明细做质量**
   - 费用、token、credits、请求数、活跃天数、今日、按日历史、按模型、按 Key 分解读 `DailyStore`（不裁剪，历史稳定，且与既有 summary 端点同口径）。
   - 质量指标（失败/取消、耗时、首字、P95、流式、思考 token）只存在于明细记录，单次遍历 `UsageRecordStore` 中 `credential_id` 匹配且在 CST 区间内的记录计算；质量 Tab 标注样本来自留存明细。
   - 日汇总不存失败记录，失败数来自明细 `outcome`；失败率分母 = 留存完成样本 + 失败 + 客户端取消，三者在同一明细样本内自洽。
2. **`days` 参数语义**
   - 缺省 30；`0` 表示全部（`periodDays = 0`）；非零钳制到 `1..=366`；负数或非整数返回 400，错误文案复用 `days 须为非负整数` 风格。
3. **聚合结构归属**
   - 纯统计结构与方法放在 `src/model/usage/daily.rs`（`CredentialUsageStats`、`CredentialUsageDayStat`、`CredentialUsageModelStat`、`CredentialUsageKeyStat`、`UsageQualityStats` 等），复用 `DailyKey` / `DayTotals` 与 `cst_date_of`；`CredentialUsageKeyStat` 只带 `api_key_id`，名称与脱敏在 admin handler 层补齐（model 层不依赖 `ApiKeyManager`）。
4. **按 Key 脱敏**
   - Handler 通过 `state.api_key_manager.list()` 构建 `id → (name, masked)` 映射；`apiKeyId = 0` 返回 `null`（前端显示「主密钥」）；脱敏串与前端 `lib/api-key-form.ts::formatMaskedApiKey` 同口径：长度 ≤ 14 原样返回，否则前 7 位 + `...` + 末 4 位。
5. **前端结构与共享原语**
   - 弹窗容器沿用 `balance-dialog.tsx` 的 `credential-dialog flex max-h-[90vh] flex-col overflow-hidden sm:max-w-[960px] rounded-2xl bg-glass-pop`，内容卡片用 `rounded-xl border border-transparent bg-surface-2`。
   - Tab 与范围复用 `toolbar.tsx` 的 `Segmented`；按钮用 `ui/button` 的 `Button`；加载态用 `Loader2` / `RefreshCw` + `animate-spin`；图标用 `lucide-react`。
   - 趋势图复用 `DailyCreditsTrendChart`（credits 点列），历史按 CST 日期零填充后传入。
   - 模型分布 / 按 Key 分解用进度条列表（`bg-track` 轨道 + `bg-brand` 填充），指标切换复用 `Segmented`。
   - 纯计算函数（区间选项、零填充、模型与 Key 指标取值与排序、最高模型选取（请求数最高、并列取 credits 更高者）、质量档位、查看日志区间映射）集中在 `src/lib/account-usage.ts`，便于 `node --test` 直接导入测试。
   - 质量卡片语义档位：失败率 ≥ 10% danger / ≥ 3% warn / 其余 ok；平均首字 ≥ 5000ms danger / ≥ 2000ms warn / 其余中性；P95 ≥ 30000ms danger / ≥ 10000ms warn / 其余中性；流式与思考占比中性；样本数为 0 一律中性且数值显示 `–`。
   - 趋势图空态判定在弹窗内：`totalRequests === 0`、固定范围零填充后全为零、或全部范围 `history` 点数 < 2 时显示空态文案，不把全零点列传给 `DailyCreditsTrendChart`。
6. **入口与跳转**
   - 账号行操作列在「thinking adaptive」开关与「余额」钱包图标之间插入 `BarChart3` 图标按钮，`title`/`aria-label` 为 `credentials.viewUsage`（使用详情），复用 `ICON_BTN`。
   - 弹窗挂载在 `dashboard.tsx`（与 `TestConnectionDialog` 同级），状态 `usageCredentialId`，`key` 按账号隔离；「查看日志」回调关闭弹窗并切换 `dailyView = 'list'`、`dailyCredentialId = credentialId`、`dailyApiKeyId = null`、`setDailyFromSidebar(true)`（隐藏返回键）、递增 `dailyStatsRemountKey`（让 `DailyStatsPage` 重新挂载以应用新区间，避免残留旧 range state）、`dailyRange` / `dailyCustomRange` 按范围映射：7 → `'7'`，30 → `'30'`，90 → 自定义最近 90 天 CST，全部 → 自定义 `stats.fromDate ~ stats.toDate`。
7. **后端聚合实现**
   - 公开结构（`CredentialUsageStats`、`CredentialUsageDayStat`、`CredentialUsageModelStat`、`CredentialUsageKeyStat`、`UsageQualityStats`）定义在 `src/model/usage/daily.rs` 并在 `src/model/usage/mod.rs` 以 `pub use daily::{...}` 导出（`mod daily;` 是私有模块，admin 层无法直接命名）。
   - 质量指标遍历在 `UsageRecordStore`（`src/model/usage/mod.rs`）新增按 `credential_id` 索引的只读迭代器（不复制记录，避免 `collect_by_credential_newest_first` 的整表克隆），并在 `spawn_blocking` 中持有读锁完成聚合。
   - 聚合函数拆为 `get_usage_stats_for_credential(credential_id, days)` 与 `get_usage_stats_for_credential_at(credential_id, days, now)`（与既有 `get_all_summaries_at` 同模式），测试注入固定 `now` 避免 CST 午夜抖动。
   - 日汇总按 `credential_id` 过滤需对 `DailyStore::map` 做全表 `iter()` 扫描（`DailyKey` 键序以 `api_key_id` 优先），与既有 `sum_credential` 同量级；60s 轮询触发一次内存只读扫描，可接受，不做索引重构。

## 风险 / 权衡
- **并发读锁竞争**：质量聚合遍历 `UsageRecordStore`（`parking_lot::RwLock`）期间会阻塞主请求路径的 `push_and_prune` 写锁；全量区间账号存满 10 万条明细时遍历耗时较长。应对：使用只读索引迭代器 + `spawn_blocking`，不复制记录；单次遍历为 O(该账号留存条数)，不跨账号扫描。
- **日汇总全表扫描**：按 `credential_id` 过滤只能全表遍历 `DailyStore::map`，成本与全站日汇总总行数成正比（既有 summary 端点同口径）；弹窗 60s 轮询每次 1 次 O(总行数) 只读扫描，行数受天数 × 账号数 × 模型数约束，可接受。
- **测试时间稳定性**：函数内部以 `Utc::now()` 取今日与区间边界；测试改用 `get_usage_stats_for_credential_at` 注入固定 `now` 并据此构造日期，避免 CST 午夜前后断言不稳定。
- **日汇总上线前的历史缺失**：`DailyStore` 为后引入，更早的明细已被裁剪，概览「全部」汇总以日汇总为上限，与明细质量样本在极老账号上可能时间范围不一致；沿用既有 summary 端点口径，不做额外处理。
- **README 端点表范围**：现有 README Admin API 表未列出 `/usage/*` 系列既有端点；本次仅补新增的 `/api/admin/credentials/:id/usage/stats` 一行（最小改动），不补齐既有端点。`docs/使用指南.md` 与 Admin 内置文档页（`web-ui/admin-ui/src/components/docs/*.ts`）已核对无端点表，不改。
- **质量指标受明细裁剪影响**：`records` 每 Key 与每凭证各至多 100,000 条；超限时质量样本少于区间请求数。已在 UI 与 spec 中明确口径，不做额外落盘。
- **日汇总与明细的请求数可能不一致**：失败/取消只在明细，因此质量 Tab 的「完成样本」以明细为准，不应用日汇总请求数做分母。
- **「全部」范围数据量大**：`history` 返回日汇总中该账号全部活跃日，前端零填充只对固定范围做，全部范围直接用 `history` 升序点列；若仅 1 个点或 0 个点，或固定范围全零时，趋势图显示空态文案（由弹窗判定，不传全零点列）。
- **弹窗复用 `DailyCreditsTrendChart` 的标题固定为「积分消耗趋势」**：与截图「费用趋势」文案不同，但符合本仓库既有组件语义；不为此修改共享图表组件的接口。
- **操作列宽度**：`account-table.tsx` 的 `COLUMNS` 固定操作列宽 198px，新增 27px 图标后需在 >=1024px 实测确认不折行/不溢出；若溢出则在同列内调整间距，不改表格其他列。
- **API Key 名称缺失**：`apiKeyId > 0` 但 Key 已删除或 `api_key_manager` 未启用时 `apiKeyName`/`apiKeyMasked` 为 `null`，前端回退显示 `Key #<id>`；`apiKeyId=0` 显示「主密钥」。

## 迁移方案
纯新增端点与前端弹窗，不改既有数据结构、落盘文件格式或配置。无需数据迁移；回滚仅需撤回本次提交。
