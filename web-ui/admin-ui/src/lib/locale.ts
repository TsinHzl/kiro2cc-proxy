// Copyright (c) 2026 Harllan He. Licensed under MIT.
import type { TFunction } from 'i18next'
import i18n from '@/i18n'

export function localeTag(): string {
  return i18n.language === 'en' ? 'en-US' : 'zh-CN'
}

export function formatTokenCount(n: number): string {
  return n.toLocaleString(localeTag())
}

const compactRequests = new Intl.NumberFormat('en-US', { notation: 'compact', maximumFractionDigits: 2 })

export function formatRequests(count: number): string {
  return compactRequests.format(count).replace('K', 'k')
}

/** 紧凑 SI 缩写：764573906 → 764.57M，用于表格内避免超长数字撑高行高 */
export function formatCompactToken(n: number): string {
  const trim = (s: string) => s.replace(/(\.\d*?)0+$/, '$1').replace(/\.$/, '')
  if (n >= 1e9) return `${trim((n / 1e9).toFixed(2))}B`
  if (n >= 1e6) return `${trim((n / 1e6).toFixed(2))}M`
  if (n >= 1e3) return `${trim((n / 1e3).toFixed(1))}K`
  return n.toLocaleString(localeTag())
}

/** 积分数值展示：最多两位小数，末尾 0 不展示（6.00 → 6、943.70 → 943.7、4.10 → 4.1） */
export function formatCredits(n: number): string {
  return n.toFixed(2).replace(/(\.\d*?)0+$/, '$1').replace(/\.$/, '')
}

export function formatDateTime(dateStr: string): string {
  return new Date(dateStr).toLocaleString(localeTag(), {
    year: 'numeric', month: '2-digit', day: '2-digit',
    hour: '2-digit', minute: '2-digit', second: '2-digit',
  })
}

/** 月-日 时:分（省略年份）：zh-CN 为 11/13 14:32，en-US 为 11/13, 02:32 PM */
export function formatMonthDayTime(timestampMs: number): string {
  return new Date(timestampMs).toLocaleString(localeTag(), {
    month: '2-digit', day: '2-digit',
    hour: '2-digit', minute: '2-digit',
  })
}

/** 相对时间：账号行与工具栏共用。 */
export function formatAgo(timestamp: number, t: TFunction, nowMs: number = Date.now()): string {
  const diff = nowMs - timestamp
  if (diff < 0) return t('credentials.justNow')
  const seconds = Math.floor(diff / 1000)
  if (seconds < 60) return t('credentials.secondsAgo', { count: seconds })
  const minutes = Math.floor(seconds / 60)
  if (minutes < 60) return t('credentials.minutesAgo', { count: minutes })
  const hours = Math.floor(minutes / 60)
  if (hours < 24) return t('credentials.hoursAgo', { count: hours })
  return t('credentials.daysAgo', { count: Math.floor(hours / 24) })
}
