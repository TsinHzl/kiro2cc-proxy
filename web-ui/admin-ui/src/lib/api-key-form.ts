// Copyright (c) 2026 Harllan He. Licensed under MIT.
import type { ApiKeyItem, CredentialStatusItem } from '@/types/api'

export type DurationUnit = 'hours' | 'days'
export type LimitMode = 'date' | 'quota'
export type QuotaUnit = 'usd' | 'credits'

export interface DurationOption {
  value: number
  unit: DurationUnit
}

export const QUICK_DURATION_OPTIONS: readonly DurationOption[] = [
  { value: 1, unit: 'hours' },
  { value: 3, unit: 'hours' },
  { value: 6, unit: 'hours' },
  { value: 12, unit: 'hours' },
  { value: 1, unit: 'days' },
  { value: 3, unit: 'days' },
  { value: 7, unit: 'days' },
]

export const QUOTA_PRESETS: Readonly<Record<QuotaUnit, readonly number[]>> = {
  usd: [100, 500, 1000],
  credits: [1000, 5000, 10000],
}

const HOUR_MS = 3_600_000
const DAY_MS = 86_400_000

/** 将时长数值与单位换算为后端使用的天数 */
export function toDurationDays(value: number, unit: DurationUnit): number {
  return unit === 'hours' ? value / 24 : value
}

/** 掩码展示 API Key（与表格行保持同一截断口径） */
export function formatMaskedApiKey(key: string): string {
  if (key.length <= 14) return key
  return `${key.slice(0, 7)}...${key.slice(-4)}`
}

/** 校验正整数输入（时长至少 1；允许清空返回 '' 以支持重新输入） */
export function sanitizeDurationInput(raw: string): number | '' {
  const digits = raw.replace(/\D/g, '')
  if (digits === '') return ''
  const parsed = Number(digits)
  if (!Number.isFinite(parsed) || parsed <= 0) return ''
  return Math.floor(parsed)
}

/** 校验正数额度输入（允许小数，保留中间输入态如 "12."，非法字符过滤） */
export function sanitizeQuotaInput(raw: string): string {
  const cleaned = raw.replace(/[^\d.]/g, '')
  const firstDot = cleaned.indexOf('.')
  if (firstDot === -1) return cleaned
  return `${cleaned.slice(0, firstDot + 1)}${cleaned.slice(firstDot + 1).replace(/\./g, '')}`
}

/** 将额度字符串解析为有效正数；无效或 <= 0 返回 null */
export function parsePositiveQuota(raw: string | number): number | null {
  const num = typeof raw === 'number' ? raw : Number(raw.trim())
  if (!Number.isFinite(num) || num <= 0) return null
  return num
}

/** 计算距过期时间的剩余分解；时间戳无效时返回 null */
export function getRemainingBreakdown(
  expiresAtIso: string | null | undefined,
  nowMs: number = Date.now(),
): { expired: boolean; days: number; hours: number; minutes: number } | null {
  if (!expiresAtIso) return null
  const expMs = Date.parse(expiresAtIso)
  if (!Number.isFinite(expMs)) return null
  const diff = expMs - nowMs
  if (diff <= 0) return { expired: true, days: 0, hours: 0, minutes: 0 }
  const totalMinutes = Math.max(1, Math.ceil(diff / 60_000))
  const days = Math.floor(totalMinutes / (60 * 24))
  const hours = Math.floor((totalMinutes % (60 * 24)) / 60)
  const minutes = totalMinutes % 60
  return { expired: false, days, hours, minutes }
}

export type EditedExpiryPreview =
  | { kind: 'unchanged_expiry'; expiresAtMs: number }
  | { kind: 'unchanged_expired'; expiresAtMs: number }
  | { kind: 'unchanged_pending' }
  | { kind: 'unchanged_never' }
  | { kind: 'unchanged_from_quota' }
  | { kind: 'never' }
  | { kind: 'invalid' }
  | { kind: 'extend_existing'; targetDateMs: number }
  | { kind: 'activate_now'; targetDateMs: number }
  | { kind: 'pending_lazy'; value: number; unit: DurationUnit }

/**
 * 计算编辑 API Key 处于「按日期」模式时保存后的真实语义预览，
 * 与后端 `ApiKeyManager::update`（src/model/api_key.rs）分支严格对齐。
 */
export function computeEditedExpiryPreview(
  key: ApiKeyItem,
  duration: number | null | '',
  unit: DurationUnit,
  expiryDirty: boolean,
  nowMs: number = Date.now(),
): EditedExpiryPreview {
  const currentlyPending = key.durationDays != null && !key.activatedAt
  const existingExpMs = key.expiresAt ? Date.parse(key.expiresAt) : Number.NaN
  const hasParsedExp = Number.isFinite(existingExpMs)

  if (!expiryDirty) {
    if (key.spendingLimit != null) return { kind: 'unchanged_from_quota' }
    if (currentlyPending) return { kind: 'unchanged_pending' }
    if (hasParsedExp) {
      return existingExpMs <= nowMs
        ? { kind: 'unchanged_expired', expiresAtMs: existingExpMs }
        : { kind: 'unchanged_expiry', expiresAtMs: existingExpMs }
    }
    return { kind: 'unchanged_never' }
  }

  if (duration === null) return { kind: 'never' }
  if (typeof duration !== 'number' || !Number.isFinite(duration) || duration < 1) {
    return { kind: 'invalid' }
  }

  const durationMs = Math.round(duration * (unit === 'hours' ? HOUR_MS : DAY_MS))
  const hasActiveExpiry =
    key.enabled &&
    !currentlyPending &&
    key.activatedAt != null &&
    hasParsedExp &&
    existingExpMs > nowMs

  if (hasActiveExpiry) {
    return { kind: 'extend_existing', targetDateMs: existingExpMs + durationMs }
  }
  if (key.enabled && !currentlyPending) {
    return { kind: 'activate_now', targetDateMs: nowMs + durationMs }
  }
  return { kind: 'pending_lazy', value: duration, unit }
}

/** 按昵称、邮箱或编号过滤绑定账号选项 */
export function filterCredentialsForPicker(
  credentials: readonly CredentialStatusItem[],
  query: string,
): CredentialStatusItem[] {
  const trimmed = query.trim().toLowerCase()
  if (!trimmed) return [...credentials]
  const normalizedIdQuery = trimmed.startsWith('#') ? trimmed.slice(1) : trimmed
  return credentials.filter((c) => {
    const idMatch = normalizedIdQuery !== '' && String(c.id).includes(normalizedIdQuery)
    const emailMatch = (c.email ?? '').toLowerCase().includes(trimmed)
    const nicknameMatch = (c.nickname ?? '').toLowerCase().includes(trimmed)
    return idMatch || emailMatch || nicknameMatch
  })
}

/**
 * 计算打开编辑弹窗或点击「恢复不变」时的初始时长与单位：
 * - 待激活 Key：带入当前配置的懒激活时长（<1 天换算为小时）
 * - 永不过期 / 按额度 Key：带入 null（对应「永不过期」）
 * - 已激活带过期时间 / 已过期 Key：置为 ''（不预选中任何续期档位，避免误导用户）
 */
export function getInitialEditDuration(key: ApiKeyItem): {
  duration: number | null | ''
  unit: DurationUnit
} {
  if (key.spendingLimit != null) {
    return { duration: null, unit: 'days' }
  }
  const currentlyPending = key.durationDays != null && !key.activatedAt
  if (currentlyPending && key.durationDays != null) {
    if (key.durationDays < 1) {
      return {
        duration: Math.max(1, Math.round(key.durationDays * 24 * 100) / 100),
        unit: 'hours',
      }
    }
    return { duration: key.durationDays, unit: 'days' }
  }
  if (key.expiresAt == null && key.durationDays == null) {
    return { duration: null, unit: 'days' }
  }
  return { duration: '', unit: 'days' }
}
