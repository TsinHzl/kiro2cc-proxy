// Copyright (c) 2026 Harllan He. Licensed under MIT.
import type {
  CredentialUsageKeyStat,
  CredentialUsageModelStat,
  CredentialUsageStats,
  UsageQualityStats,
} from '@/types/api'

/** 范围选项键：fixed 行为 7 / 30 / 90 天，all 为全部 */
export type UsageRangeKey = '7' | '30' | '90' | 'all'

export const USAGE_RANGE_OPTIONS: Array<{ key: UsageRangeKey; days: number; labelKey: string }> = [
  { key: '7', days: 7, labelKey: 'usageDetail.range7d' },
  { key: '30', days: 30, labelKey: 'usageDetail.range30d' },
  { key: '90', days: 90, labelKey: 'usageDetail.range90d' },
  { key: 'all', days: 0, labelKey: 'usageDetail.rangeAll' },
]

/** 范围 → 后端 days 参数（all → 0） */
export function usageRangeToDays(range: UsageRangeKey): number {
  return USAGE_RANGE_OPTIONS.find((option) => option.key === range)?.days ?? 30
}

/** 范围说明文案：固定档显示天数，all 显示全部（基于实际活跃天数） */
export function rangeSummaryText(
  range: UsageRangeKey,
  periodDays: number,
  t: (key: string, options?: Record<string, unknown>) => string,
): string {
  if (range === 'all') return t('usageDetail.rangeSummaryAll')
  const days = periodDays > 0 ? periodDays : usageRangeToDays(range)
  return t('usageDetail.rangeSummaryDays', { days })
}

export type UsageMetricKey = 'requests' | 'tokens' | 'cost'

export const USAGE_METRIC_OPTIONS: Array<{ key: UsageMetricKey; labelKey: string }> = [
  { key: 'requests', labelKey: 'usageDetail.metricRequests' },
  { key: 'tokens', labelKey: 'usageDetail.metricTokens' },
  { key: 'cost', labelKey: 'usageDetail.metricCost' },
]

interface MetricCarrier {
  requests: number
  inputTokens: number
  outputTokens: number
  cost: number
}

/** 指标取值：tokens = 输入 + 输出（输入已含缓存命中） */
export function usageMetricValue(
  item: Pick<MetricCarrier, 'requests' | 'inputTokens' | 'outputTokens' | 'cost'>,
  metric: UsageMetricKey,
): number {
  switch (metric) {
    case 'tokens':
      return (item.inputTokens ?? 0) + (item.outputTokens ?? 0)
    case 'cost':
      return item.cost ?? 0
    default:
      return item.requests ?? 0
  }
}

/** 模型分布排序：按所选指标降序，并列保持请求数降序，再按模型名升序 */
export function sortUsageModels(
  models: CredentialUsageModelStat[],
  metric: UsageMetricKey,
): CredentialUsageModelStat[] {
  return [...models].sort((a, b) => {
    const diff = usageMetricValue(b, metric) - usageMetricValue(a, metric)
    if (diff !== 0) return diff
    const reqDiff = b.requests - a.requests
    if (reqDiff !== 0) return reqDiff
    return a.model.localeCompare(b.model)
  })
}

/** 按 Key 分解排序：按所选指标降序，并列请求数降序，再按 apiKeyId 升序 */
export function sortUsageKeys(
  keys: CredentialUsageKeyStat[],
  metric: UsageMetricKey,
): CredentialUsageKeyStat[] {
  return [...keys].sort((a, b) => {
    const diff = usageMetricValue(b, metric) - usageMetricValue(a, metric)
    if (diff !== 0) return diff
    const reqDiff = b.requests - a.requests
    if (reqDiff !== 0) return reqDiff
    return a.apiKeyId - b.apiKeyId
  })
}

/** 最高模型：按请求数最高，并列取 credits 更高者，再按模型名升序 */
export function pickTopModel(
  models: CredentialUsageModelStat[],
): CredentialUsageModelStat | null {
  if (models.length === 0) return null
  return models.reduce((best, item) => {
    if (item.requests !== best.requests) return item.requests > best.requests ? item : best
    if (item.credits !== best.credits) return item.credits > best.credits ? item : best
    return item.model.localeCompare(best.model) < 0 ? item : best
  })
}

/** Key 显示名：apiKeyId=0 为主密钥；有名称用名称，否则回退 `Key #<id>` */
export function keyDisplayName(item: CredentialUsageKeyStat, t: (key: string) => string): string {
  if (item.apiKeyId === 0) return t('usageDetail.mainKey')
  return item.apiKeyName?.trim() ? item.apiKeyName : `Key #${item.apiKeyId}`
}

/** 区间内按 CST 日期零填充序列（升序），固定范围用于趋势图 */
export function buildUsageDayWindow(
  history: CredentialUsageStats['history'],
  days: number,
  fromDate: string,
): Array<{ date: string; credits: number }> {
  if (days <= 0 || !fromDate) return []
  const byDate = new Map(history.map((d) => [d.date, d]))
  const [y, m, d] = fromDate.split('-').map(Number)
  const startMs = Date.UTC(y, (m || 1) - 1, d || 1)
  const DAY_MS = 86_400_000
  return Array.from({ length: days }, (_, i) => {
    const date = new Date(startMs + i * DAY_MS).toISOString().slice(0, 10)
    return { date, credits: byDate.get(date)?.credits ?? 0 }
  })
}

/** 「全部」范围的趋势点：直接用 history 升序点列（不零填充） */
export function buildAllRangePoints(
  history: CredentialUsageStats['history'],
): Array<{ date: string; credits: number }> {
  return [...history]
    .sort((a, b) => a.date.localeCompare(b.date))
    .map((d) => ({ date: d.date, credits: d.credits }))
}

/** 趋势图空态判定：无请求、全零点列或点数 < 2 时显示空态，不传给图表组件 */
export function shouldShowTrendEmpty(points: Array<{ credits: number }>, totalRequests: number): boolean {
  if (totalRequests <= 0) return true
  if (points.length < 2) return true
  return points.every((p) => !(p.credits > 0))
}

export type QualityTone = 'ok' | 'warn' | 'danger' | 'neutral'

/** 失败率档位：≥ 10% danger、≥ 3% warn、其余 ok；无样本为 neutral */
export function errorRateTone(rate: number, attempts: number): QualityTone {
  if (attempts <= 0) return 'neutral'
  if (rate >= 10) return 'danger'
  if (rate >= 3) return 'warn'
  return 'ok'
}

/** 耗时档位（平均首字 / P95）：样本为 0 中性；≥ max 为 danger；≥ mid 为 warn；其余中性 */
export function latencyTone(ms: number, samples: number, mid: number, max: number): QualityTone {
  if (samples <= 0) return 'neutral'
  if (ms >= max) return 'danger'
  if (ms >= mid) return 'warn'
  return 'neutral'
}

/** 质量卡片是否应显示占位符（样本数为 0） */
export function qualityValueOrDash(value: string, samples: number): string {
  return samples > 0 ? value : '–'
}

/** 「查看日志」跳转的区间映射：7/30 走固定分段，90/all 走自定义 CST 闭区间 */
export type LogJumpRange =
  | { kind: 'preset'; range: '7' | '30' }
  | { kind: 'custom'; from: string; to: string }

export function jumpRangeForLogs(
  range: UsageRangeKey,
  stats: Pick<CredentialUsageStats, 'fromDate' | 'toDate'> | null,
  todayCst: string,
  cstDate: (daysAgo: number) => string,
): LogJumpRange | null {
  if (range === '7') return { kind: 'preset', range: '7' }
  if (range === '30') return { kind: 'preset', range: '30' }
  if (range === '90') return { kind: 'custom', from: cstDate(89), to: todayCst }
  if (!stats) return null
  return { kind: 'custom', from: stats.fromDate, to: stats.toDate }
}

/** 平均响应展示（毫秒 → 秒，保留 2 位小数） */
export function formatAvgDuration(ms: number, samples: number): string {
  if (samples <= 0 || !(ms > 0)) return '–'
  return `${(ms / 1000).toFixed(2)}s`
}

/** 质量指标中文单位样本描述用的百分比文本（保留 1 位小数） */
export function formatRatePercent(rate: number): string {
  return `${(Number.isFinite(rate) ? rate : 0).toFixed(1)}%`
}

/** 思考 token 占比是否可算（分母输出 token > 0） */
export function thinkingShare(q: UsageQualityStats, totalOutputTokens: number): string {
  if (totalOutputTokens <= 0) return '–'
  return formatRatePercent(q.thinkingTokenRate)
}
