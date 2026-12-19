# 任务清单：add-account-usage-dialog

## 状态：ARCHIVED

## 任务
- [x] 后端用量统计聚合：在 `src/model/usage/daily.rs` 新增 `CredentialUsageStats`、`CredentialUsageDayStat`、`CredentialUsageModelStat`、`CredentialUsageKeyStat`、`UsageQualityStats` 结构与 `UsageTracker::get_usage_stats_for_credential(credential_id, days)` / `get_usage_stats_for_credential_at(credential_id, days, now)`（日汇总聚合 + 留存明细质量指标），在 `src/model/usage/mod.rs` 通过 `pub use daily::{...}` 导出新结构，并在 `UsageRecordStore`（`src/model/usage/mod.rs`）新增按 `credential_id` 的只读迭代器（不克隆记录）；在 `src/model/usage/tests.rs` 用 `_at` 注入固定 `now` 构造多日 / 多模型 / 多 Key / 失败与取消记录 / `credential_id=None` 旧记录 / 边界（无记录、days=0、days 钳制 999→366、days=1、P95）单元测试；验证：`cargo test usage_stats` 通过
- [x] 后端统计端点：在 `src/admin/api_keys.rs` 新增 `get_credential_usage_stats` handler（解析与校验 `days`、`spawn_blocking` 内聚合、补齐 `apiKeyName`/`apiKeyMasked`，`apiKeyId=0` 或查询不到时为 `null`），在 `src/admin/router.rs` 挂载 `GET /credentials/{id}/usage/stats`；在 `src/admin/api_keys.rs` 测试模块补充 days 缺省 / 0 / 钳制 / 400、Key 名称补齐与缺失回退、503 用例；验证：`cargo test admin::api_keys` 通过
- [x] 前端类型、API 与 Hook：`web-ui/admin-ui/src/types/api.ts` 新增统计相关类型，`src/api/credentials.ts` 新增 `getCredentialUsageStats`，`src/hooks/use-credentials.ts` 新增 `useCredentialUsageStats`（60s 轮询、按 id 与 days 查询）；验证：`cd web-ui/admin-ui && npm run build`（`tsc -b && vite build`）通过
- [x] 前端纯函数与测试：新建 `web-ui/admin-ui/src/lib/account-usage.ts`（区间选项与 days 映射、趋势零填充与空态判定、模型与 Key 指标取值与排序、最高模型选取含并列规则、质量档位、查看日志范围映射）与 `scripts/account-usage.test.mjs`（含 `usageDetail` i18n 键对齐）；验证：`cd web-ui/admin-ui && npm test` 通过
- [x] i18n 文案：`web-ui/admin-ui/src/i18n/locales/zh.json` 与 `en.json` 同步新增 `usageDetail` 命名空间全部键与 `credentials.viewUsage`；验证：`cd web-ui/admin-ui && npm test` 中 i18n 键对齐用例通过
- [x] 用量详情弹窗组件：新建 `web-ui/admin-ui/src/components/account-usage-dialog.tsx` 实现顶部账号信息与状态徽章、查看日志按钮、Tab（概览 / 明细 / 质量）与范围（7 天 / 30 天 / 90 天 / 全部）切换及三 Tab 内容、质量卡片档位着色、加载 / 错误 / 空态（含趋势图空态判定），API Key 名称缺失回退显示 `Key #<id>`、`apiKeyId=0` 显示「主密钥」，复用 Dialog、Button、Segmented、DailyCreditsTrendChart 等共享原语；验证：`npm run build` 通过且 Playwright 浏览器核对三 Tab 渲染
- [x] 账号行入口与日志跳转：`web-ui/admin-ui/src/components/account-row.tsx` 操作列新增「使用详情」图标按钮，`dashboard/credential-list.tsx` 传递 `onViewUsage`，`dashboard.tsx` 新增 `usageCredentialId` 状态、挂载弹窗并实现「查看日志」跳转使用日志页（设置 `dailyCredentialId`、`dailyApiKeyId=null`、`dailyFromSidebar=true`、递增 `dailyStatsRemountKey` 与区间映射）；验证：浏览器点击行内按钮打开弹窗、点击查看日志落到使用日志页且账号筛选与区间正确
- [x] 文档同步：`README.md` 与 `README.en.md` 的 Admin API 端点表补充 `/api/admin/credentials/:id/usage/stats`（`docs/使用指南.md` 与 `components/docs/*.ts` 已核对无端点表）；验证：`grep -n "usage/stats" README.md README.en.md` 命中两处
- [x] 整体验证：运行 `cargo fmt --check`、`cargo clippy --all-targets`、`cargo test`；`cd web-ui/admin-ui && npm run build && npm test && npm run check:contrast`；本地服务真实接口与 >=1024px 浏览器视觉/交互核对（操作列 198px 内不折行不溢出，浅色与深色主题）；验证：全部命令退出码为 0 并记录通过/忽略数量与对比度审计结论

## 验收标准
- [x] `GET /api/admin/credentials/{id}/usage/stats` 返回 spec 定义的完整字段，days 缺省 30、`0` 为全部、非零钳制 1..=366（`days=999` 返回 `periodDays=366` 且 `fromDate` 按 366 天计算）、非法 400、禁用用量追踪 503
- [x] 聚合口径与 delta spec 一致：活跃天数与日均按活跃天数计算、缓存命中率 `cacheRead/input`、最高费用日 / 最高请求日并列规则、历史升序、模型按 credits 降序、Key 按请求数降序并补齐名称与脱敏（`apiKeyId=0` 或缺失为 `null`）、质量指标口径与公式一致
- [x] 账号表格操作列出现「使用详情」按钮，点击打开标题含账号名的弹窗，默认概览 Tab + 30 天范围，切换账号状态隔离
- [x] 弹窗三 Tab（概览 / 明细 / 质量）与四档范围（7 天 / 30 天 / 90 天 / 全部）内容与切换行为符合 spec，加载 / 错误 / 无数据态正常
- [x] 「查看日志」关闭弹窗并跳转到使用日志页，账号筛选保持且 7 / 30 / 90 / 全部映射到正确区间
- [x] `usageDetail` 中英文键对齐且非空，`account-usage.test.mjs` 全部通过
- [x] `cargo fmt --check`、`cargo clippy --all-targets`、`cargo test`、`npm run build`、`npm test`、`npm run check:contrast` 全部通过
- [x] 桌面端（>=1024px）账号表格操作列 198px 内不折行不溢出、弹窗布局无回归，`npm run check:contrast` 通过（浅色与深色主题令牌审计通过）
