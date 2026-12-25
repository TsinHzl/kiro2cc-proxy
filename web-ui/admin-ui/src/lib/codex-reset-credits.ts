// Copyright (c) 2026 Harllan He. Licensed under MIT.
import type { ResetCreditItem } from '@/types/codex'

/** 7 天内到期的重置券高亮提示 */
export const EXPIRING_SOON_MS = 7 * 24 * 60 * 60 * 1000

/**
 * 按过期时间升序排列重置券（最快过期的在前）；无效过期时间的条目丢弃。
 * 返回带解析后毫秒时间戳的条目，便于渲染高亮与排序。
 */
export function sortResetCredits(
  credits: ResetCreditItem[] | null | undefined,
): Array<{ key: string; expiresAtMs: number; credit: ResetCreditItem }> {
  if (!credits) return []
  return credits
    .map((credit, index) => {
      const expiresAtMs = Date.parse(credit.expiresAt)
      return Number.isFinite(expiresAtMs)
        ? { key: credit.id || String(index), expiresAtMs, credit }
        : null
    })
    .filter((item): item is { key: string; expiresAtMs: number; credit: ResetCreditItem } => item !== null)
    .sort((a, b) => a.expiresAtMs - b.expiresAtMs || a.key.localeCompare(b.key))
}

/** 是否临近过期（7 天内） */
export function isExpiringSoon(expiresAtMs: number, nowMs: number): boolean {
  return expiresAtMs - nowMs <= EXPIRING_SOON_MS
}

/** 格式化过期时间为 YYYY-MM-DD HH:mm:ss（按给定时区偏移分钟数，默认 UTC+8 / 北京时间） */
export function formatCreditExpiry(iso: string, offsetMinutes = 480): string {
  const ms = Date.parse(iso)
  if (!Number.isFinite(ms)) return '—'
  const date = new Date(ms + offsetMinutes * 60_000)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${date.getUTCFullYear()}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())} ${pad(date.getUTCHours())}:${pad(date.getUTCMinutes())}:${pad(date.getUTCSeconds())}`
}

/** 格式化未来的重置时间；缺失、无效或已过期返回 null */
export function formatResetTime(
  iso: string | null | undefined,
  nowMs = Date.now(),
  offsetMinutes = 480,
): string | null {
  if (!iso) return null
  const ms = Date.parse(iso)
  return Number.isFinite(ms) && ms > nowMs ? formatCreditExpiry(iso, offsetMinutes) : null
}
