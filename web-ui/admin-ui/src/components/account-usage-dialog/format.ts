// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { formatCompactToken, localeTag } from '@/lib/locale'
import type { UsageMetricKey } from '@/lib/account-usage'

/** 整数格式化（千分位） */
export const fmtInt = (n: number): string => Math.round(Number(n || 0)).toLocaleString(localeTag())

/** Credits 简写：≥ 1 保留 2 位小数，否则保留 4 位（与 usage-log-table 的 Credits 展示口径一致） */
export const fmtCredits = (n: number): string => {
  const v = Number(n || 0)
  return v >= 1 ? v.toFixed(2) : v.toFixed(4)
}

/** Credits 精确值：固定 4 位小数 */
export const fmtCreditsExact = (n: number): string => Number(n || 0).toFixed(4)

/** 日均请求等小数值：最多保留 2 位小数（不取整） */
export const fmtAvg = (n: number): string =>
  Number(n || 0).toLocaleString(localeTag(), { maximumFractionDigits: 2 })

/** 按指标格式化标量值（tokens → 紧凑单位；credits → Credits；其余整数） */
export function formatMetricValue(value: number, metric: UsageMetricKey): string {
  if (metric === 'tokens') return formatCompactToken(value)
  if (metric === 'credits') return fmtCredits(value)
  return fmtInt(value)
}

/** 占比百分比（0..100），分母 ≤ 0 时为 0 */
export function metricPercent(part: number, total: number): number {
  return total > 0 ? Math.min(100, Math.max(0, (part / total) * 100)) : 0
}

export const METRIC_LABEL_KEY: Record<UsageMetricKey, string> = {
  requests: 'usageDetail.metricRequests',
  tokens: 'usageDetail.metricTokens',
  credits: 'usageDetail.metricCredits',
}

export type Translate = (key: string, options?: Record<string, unknown>) => string
