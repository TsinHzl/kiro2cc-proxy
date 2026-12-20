// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { ACCOUNT_STATE_VISUAL, type AccountState } from '@/lib/account-state'
import type { CodexAccount, CodexStatus } from '@/types/codex'

/** 状态 → 复用 Kiro 账号状态的配色，文案走 codex 命名空间 */
const STATUS_TO_STATE: Record<CodexStatus, AccountState> = {
  active: 'healthy',
  rate_limited: 'warning',
  unauthorized: 'login_expired',
  error: 'error',
  disabled: 'disabled',
}

export function codexStatusVisual(status: CodexStatus) {
  const visual = ACCOUNT_STATE_VISUAL[STATUS_TO_STATE[status]]
  return { ...visual, labelKey: `codex.status.${status}` }
}

/** 套餐归一：prolite / promax 等归到 pro，企业与教育类套餐各归一类 */
export function normalizePlan(plan: string): string {
  const raw = plan.toLowerCase().trim()
  if (['prolite', 'pro_lite', 'pro-lite', 'promax', 'pro_max', 'pro-max'].includes(raw)) return 'pro'
  if (['ent26', 'enterprise_cbp_usage_based', 'enterprise_cbp_automation'].includes(raw)) return 'enterprise'
  if (raw === 'edu_plus' || raw === 'edu_pro') return 'edu'
  return raw
}

/** 套餐展示名 */
export function planLabel(plan: string): string {
  const raw = plan.toLowerCase().trim()
  const labels: Record<string, string> = {
    prolite: 'ProLite',
    pro_lite: 'ProLite',
    'pro-lite': 'ProLite',
    promax: 'ProMax',
    pro_max: 'ProMax',
    'pro-max': 'ProMax',
    self_serve_business_prolite: 'team5x',
    self_serve_business_usage_based: 'Business',
    ent26: 'Enterprise',
    enterprise_cbp_usage_based: 'Enterprise',
    enterprise_cbp_automation: 'Enterprise (Automation)',
    edu_plus: 'Edu Plus',
    edu_pro: 'Edu Pro',
  }
  return labels[raw] ?? plan
}

/** 套餐徽标配色（必须是源码中的静态类名） */
export function planTone(plan: string): string {
  switch (normalizePlan(plan)) {
    case 'pro':
      return 'text-brand bg-brand-soft'
    case 'plus':
      return 'text-ok bg-ok-soft'
    case 'team':
    case 'business':
    case 'enterprise':
    case 'edu':
    case 'k12':
      return 'text-warn bg-warn-soft'
    case 'free':
      return 'text-ink-3 bg-surface-3'
    default:
      return 'text-ink-2 bg-surface-3'
  }
}

/** 重置时间（ISO）→ Unix 秒，供 formatQuotaResetCountdown 使用；无效或已过期返回 null */
export function resetSeconds(iso: string | null): number | null {
  if (!iso) return null
  const ms = Date.parse(iso)
  return Number.isFinite(ms) ? Math.floor(ms / 1000) : null
}

/** 账号展示名：邮箱，缺失时回退 #ID */
export function codexLabel(account: Pick<CodexAccount, 'email' | 'id'>): string {
  return account.email || `#${account.id}`
}

/** 订阅续费徽标信息：日期文案、剩余天数与色调档位（参考 codex2api SubscriptionBadge） */
export interface CodexSubscriptionInfo {
  /** YYYY-MM-DD（北京时间） */
  date: string
  /** 按自然日计的剩余天数；已过期为负数 */
  daysLeft: number
  tone: 'ok' | 'warn' | 'danger'
}

/** 把 ISO 时间格式化为北京时间 YYYY-MM-DD；无效返回 null */
export function formatSubscriptionDate(iso: string | null | undefined, offsetMinutes = 480): string | null {
  if (!iso) return null
  const ms = Date.parse(iso)
  if (!Number.isFinite(ms)) return null
  const d = new Date(ms + offsetMinutes * 60_000)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())}`
}

/**
 * 计算订阅续费徽标展示信息：
 * - 已到期（含当天已过）：danger
 * - 剩余 ≤ 3 天：danger；≤ 9 天：warn；其余：ok
 * 时间无效或缺失返回 null。
 */
export function describeCodexSubscription(
  iso: string | null | undefined,
  nowMs: number = Date.now(),
): CodexSubscriptionInfo | null {
  const date = formatSubscriptionDate(iso)
  if (!date || !iso) return null
  const expiresMs = Date.parse(iso)
  if (!Number.isFinite(expiresMs)) return null
  const daysLeft = Math.ceil((expiresMs - nowMs) / 86_400_000)
  const tone: CodexSubscriptionInfo['tone'] =
    daysLeft <= 0 || daysLeft <= 3 ? 'danger' : daysLeft <= 9 ? 'warn' : 'ok'
  return { date, daysLeft, tone }
}
