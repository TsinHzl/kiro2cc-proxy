import type { CredentialStatusItem } from '@/types/api'
import { localeTag } from '@/lib/locale'
import { isRateLimitedError, isUnauthorizedError } from './admin-auth.ts'

/** 账号派生状态（design.md 决策 5：状态列 / 工具栏计数 / 筛选共用同一判定） */
export type AccountState =
  | 'query_error'
  | 'refresh_pending'
  | 'login_expired'
  | 'quota_exceeded'
  | 'quota_limit_reached'
  | 'disabled'
  | 'error'
  | 'warning'
  | 'pending'
  | 'healthy'

/** 账号显示名（昵称 → 邮箱 → #ID）：搜索、排序、头像首字母共用同一口径 */
export function accountLabel(item: CredentialStatusItem): string {
  return item.nickname || item.email || `#${item.id}`
}

/** 可识别的登录来源（Google / GitHub）：服务端无法从 token 推断，只能由用户声明 */
export type LoginSource = 'Google' | 'GitHub'

/**
 * 登录来源写入侧归一化（KAM 导出 JSON 的 `idp` 取值大小写不固定）。
 * 白名单之外的取值（含 `BuilderId`、空、未知）一律返回 undefined —— 不写入 provider：
 * - `BuilderId` 已可由 `authMethod === 'idc'` 推断，写入会与 external_idp 的 IdP 名称语义混淆
 * - 未知值写入后展示侧也无从解读，不如保持字段原值
 */
export function normalizeLoginSource(raw: string | undefined | null): LoginSource | undefined {
  const value = raw?.trim().toLowerCase()
  if (value === 'google') return 'Google'
  if (value === 'github') return 'GitHub'
  return undefined
}

/**
 * 批量导入（KAM `accounts` 格式）的 provider 归一化：在 {@link normalizeLoginSource} 的基础上
 * 额外保留 `Enterprise`（IAM Identity Center 企业版）。
 *
 * 后端据此区分企业版 IdC 账号：企业租户的 profileArn 因租户而异，不能补 BuilderId 占位符
 * （issue #43）。不并入 normalizeLoginSource，是因为后者同时驱动「添加 / 编辑账号」里
 * 仅限 social 账号的 Google / GitHub 下拉，加入 Enterprise 会让该下拉出现无法选择的值。
 */
export function normalizeImportProvider(
  raw: string | undefined | null,
): LoginSource | 'Enterprise' | undefined {
  if (raw?.trim().toLowerCase() === 'enterprise') return 'Enterprise'
  return normalizeLoginSource(raw)
}

/**
 * 登录来源展示侧派生。判定顺序：
 *   1. idc（含 BuilderId / IAM，加载时已归一化）→ BuilderId
 *   2. external_idp → Idp（调用方展示 provider 原值，如 AzureAD）
 *   3. social 且 provider 命中 Google / GitHub 白名单 → 对应来源
 *   4. 其余（social 未声明、authMethod 缺失）→ null，由调用方回退「来源未知」
 *
 * 注意：`Idp` 不是具体来源标识，只表示「来源在 provider 字段里」，调用方需自行取原值。
 */
export function loginSource(item: CredentialStatusItem): LoginSource | 'BuilderId' | 'Idp' | null {
  if (item.authMethod === 'idc') return 'BuilderId'
  if (item.authMethod === 'external_idp') return 'Idp'
  if (item.authMethod !== 'social') return null
  return normalizeLoginSource(item.provider) ?? null
}

export type AccountStateFor = (item: CredentialStatusItem) => AccountState

export function accountStateGroup(state: AccountState) {
  if (state === 'error' || state === 'warning' || state === 'query_error') return 'abnormal'
  if (state === 'refresh_pending') return 'pending'
  if (state === 'login_expired') return 'disabled'
  return state
}

/** 重复禁用会覆盖自动禁用原因，重复启用会清空失败计数。 */
export function accountStatusTargets(items: readonly CredentialStatusItem[], selected: ReadonlySet<number>) {
  const enable: number[] = []
  const disable: number[] = []
  for (const { id, disabled } of items) {
    if (!selected.has(id)) continue
    if (disabled) enable.push(id)
    else disable.push(id)
  }
  return { enable, disable }
}

export async function batchSetDisabled(
  ids: readonly number[],
  disabled: boolean,
  update: (id: number, disabled: boolean) => Promise<boolean>,
  isCurrent: () => boolean,
) {
  const failed = new Map<number, unknown>()
  let skipped = 0
  for (const id of ids) {
    if (!isCurrent()) return
    try {
      if (!await update(id, disabled)) skipped++
    } catch (error) {
      if (isUnauthorizedError(error) || isRateLimitedError(error)) return
      failed.set(id, error)
    }
  }
  if (isCurrent()) return { failed, skipped }
}

export function remainingSelection(
  current: ReadonlySet<number>,
  pending: ReadonlySet<number>,
  failed: ReadonlyMap<number, unknown>,
) {
  return new Set([...current].filter(id => !pending.has(id) || failed.has(id)))
}

/** 仅在跨过旧到期点时同步快照，不对已过期账号反复轮询。 */
export function crossedAccountExpiry(
  items: readonly CredentialStatusItem[],
  previousMs: number,
  nowMs: number,
): boolean {
  if (nowMs <= previousMs) return false
  return items.some(item => {
    if (item.disabled || !item.expiresAt) return false
    const expiry = Date.parse(item.expiresAt)
    return previousMs < expiry && expiry <= nowMs
  })
}

/** 余额可能保留上次的成功值，最近查询结果单独判断。 */
export function deriveAccountState(
  item: CredentialStatusItem,
  hasBalance: boolean,
  queryFailed: boolean,
  nowMs: number,
): AccountState {
  // 额度耗尽优先于通用「已禁用」：仪表盘禁用计数 + 工具栏「已禁用」筛选项
  // 都不应吞掉这一类，让用户能在筛选里精确看到下月自动恢复的账号
  if (item.disabled && item.disabledReason === 'quota_exceeded') return 'quota_exceeded'
  if (item.disabled && item.disabledReason === 'quota_limit_reached') return 'quota_limit_reached'
  if (item.disabled && item.disabledReason === 'invalid_refresh_token') return 'login_expired'
  if (item.disabled) return 'disabled'
  if (item.healthStatus === 'unhealthy' || item.healthStatus === 'degraded') return 'error'
  if (queryFailed) return 'query_error'
  if (item.healthStatus === 'warning') return 'warning'
  if (item.healthStatus === 'healthy' && item.expiresAt && Date.parse(item.expiresAt) <= nowMs) {
    return 'refresh_pending'
  }
  if (item.healthStatus === 'healthy' && item.successCount === 0 && !hasBalance) return 'pending'
  if (item.healthStatus === 'healthy') return 'healthy'
  // 兜底：后端 HealthStatus 日后新增变体时宁可张扬为异常，不静默显示为「健康」
  return 'error'
}

/** 单状态展现配置：标签文案 key + 标签 / 圆点 / 头像的语义色类名 */
export interface AccountStateVisual {
  labelKey: string
  /** 状态标签容器（设计稿 .tag）：文字 + 底色 + 描边 */
  tagClass: string
  /** 标签内 5px 圆点（设计稿 .tag .pip）：底色 + 2.5px 外发光 */
  pipClass: string
  /** 账号头像（设计稿 .avatar）：底色 + 文字色 */
  avatarClass: string
}

const baseVisual = {
  healthy: {
    labelKey: 'credentials.stateHealthy',
    tagClass: 'text-ok bg-ok-soft border-transparent',
    pipClass: 'bg-ok ring-[2.5px] ring-ok-soft',
    avatarClass: 'bg-ok-soft text-ok',
  },
  warning: {
    labelKey: 'credentials.stateWarning',
    tagClass: 'text-warn bg-warn-soft border-transparent',
    pipClass: 'bg-warn ring-[2.5px] ring-warn-soft',
    avatarClass: 'bg-warn-soft text-warn',
  },
  error: {
    labelKey: 'credentials.stateError',
    tagClass: 'text-danger bg-danger-soft border-transparent',
    pipClass: 'bg-danger ring-[2.5px] ring-danger-soft',
    avatarClass: 'bg-danger-soft text-danger',
  },
  pending: {
    labelKey: 'credentials.statePending',
    tagClass: 'text-brand bg-brand-soft border-transparent',
    pipClass: 'bg-brand ring-[2.5px] ring-brand-soft',
    avatarClass: 'bg-brand-soft text-brand',
  },
  disabled: {
    labelKey: 'credentials.stateDisabled',
    tagClass: 'text-ink-3 bg-surface-3 border-transparent',
    pipClass: 'bg-ink-3 ring-[2.5px] ring-surface-3',
    avatarClass: 'bg-surface-3 text-ink-3',
  },
  // 复用 danger 配色（与异常同色系）让用户一眼区分「额度耗尽」与「通用已禁用」；
  // 文案独立以便跨月自动恢复时给出更明确的提示
  quota_exceeded: {
    labelKey: 'credentials.stateQuotaExceeded',
    tagClass: 'text-danger bg-danger-soft border-transparent',
    pipClass: 'bg-danger ring-[2.5px] ring-danger-soft',
    avatarClass: 'bg-danger-soft text-danger',
  },
  quota_limit_reached: {
    labelKey: 'credentials.stateQuotaLimitReached',
    tagClass: 'text-warn bg-warn-soft border-transparent',
    pipClass: 'bg-warn ring-[2.5px] ring-warn-soft',
    avatarClass: 'bg-warn-soft text-warn',
  },
}

export const ACCOUNT_STATE_VISUAL: Record<AccountState, AccountStateVisual> = {
  ...baseVisual,
  query_error: { ...baseVisual.warning, labelKey: 'credentials.stateQueryError' },
  refresh_pending: { ...baseVisual.warning, labelKey: 'credentials.stateRefreshPending' },
  login_expired: { ...baseVisual.error, labelKey: 'credentials.stateLoginExpired' },
}

/** 可排序列（设计稿仅「账号」「剩余额度」两列可点击排序） */
export type AccountSortKey = 'account' | 'remaining'
export type SortDirection = 'asc' | 'desc'

/**
 * 排序（design.md 决策 4）。返回新数组，不修改入参。
 * - `account`：按显示名本地化比较（中文按拼音），同名回退 ID 升序
 * - `remaining`：已查询组按剩余额度排序（受 dir 控制）；未查询组恒定末位且内部按 ID 升序，
 *   避免升序时未查询账号抢占「额度最低」的语义位置
 * @param remainingOf 取该账号已查询到的剩余额度；未查询返回 null
 */
export function sortCredentials(
  list: readonly CredentialStatusItem[],
  sortKey: AccountSortKey,
  dir: SortDirection,
  remainingOf: (id: number) => number | null,
): CredentialStatusItem[] {
  const factor = dir === 'asc' ? 1 : -1
  if (sortKey === 'account') {
    return [...list].sort(
      (a, b) => accountLabel(a).localeCompare(accountLabel(b), localeTag()) * factor || a.id - b.id,
    )
  }
  const queried: CredentialStatusItem[] = []
  const unqueried: CredentialStatusItem[] = []
  list.forEach((item) => (remainingOf(item.id) === null ? unqueried : queried).push(item))
  queried.sort(
    (a, b) => ((remainingOf(a.id) ?? 0) - (remainingOf(b.id) ?? 0)) * factor || a.id - b.id,
  )
  unqueried.sort((a, b) => a.id - b.id)
  return [...queried, ...unqueried]
}
