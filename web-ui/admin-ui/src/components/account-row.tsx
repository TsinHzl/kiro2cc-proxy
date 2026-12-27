// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState } from 'react'
import type { TFunction } from 'i18next'
import { useTranslation } from 'react-i18next'
import { toast } from '@/lib/toast'
import { BarChart3, Boxes, FileText, Lightbulb, LightbulbOff, MoreHorizontal, Pencil, Plug, Power, RefreshCw, Trash2, Wallet } from 'lucide-react'
import { EditCredentialDialog } from '@/components/edit-credential-dialog'
import { CELL, DataCheckbox, ICON_BTN, ROW_HOVER } from '@/components/table-kit'
import { Button } from '@/components/ui/button'
import { QuotaPercentBadge, quotaTone } from '@/components/ui/progress'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {
  useDeleteCredential,
  useResetFailure,
  useSetDisabled,
  useUpdateCredential,
} from '@/hooks/use-credentials'
import { useNowTick } from '@/hooks/use-now-tick'
import { ACCOUNT_STATE_VISUAL, accountLabel, type AccountState } from '@/lib/account-state'
import { formatAgo, formatCredits, localeTag } from '@/lib/locale'
import { formatQuotaResetCountdown, isValidResetTimestamp } from '@/lib/quota-reset'
import { cn, extractErrorMessage, getSubscriptionColor } from '@/lib/utils'
import type { BalanceResponse, CredentialStatusItem } from '@/types/api'

/** RPM 高压阈值：设计稿把 12 染成 danger、1–3 用 accent，取 10 作分界 */
const RPM_DANGER = 10

const pad2 = (n: number) => String(n).padStart(2, '0')

/** 账号相对时间：保留先取当前时间、再解析日期的顺序。 */
function formatLastUsed(lastUsedAt: string, t: TFunction): string {
  const nowMs = Date.now()
  return formatAgo(new Date(lastUsedAt).getTime(), t, nowMs)
}

/** 绝对时间小字（设计稿 `今天 17:56` / `08-10 14:22`）：跨年退化为整日期，避免误读 */
function formatAbsolute(date: Date, t: TFunction): string {
  const now = new Date()
  const hm = `${pad2(date.getHours())}:${pad2(date.getMinutes())}`
  if (date.toDateString() === now.toDateString()) return `${t('credentials.today')} ${hm}`
  if (date.getFullYear() === now.getFullYear()) return `${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${hm}`
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`
}

export interface AccountRowProps {
  state: AccountState
  credential: CredentialStatusItem
  /** 表格展示序号（页内连续行号，与底层 ID 分离） */
  sequence: number
  /** 已查询到的余额；null = 尚未查询（参与状态派生） */
  balance: BalanceResponse | null
  /** 该账号余额正在查询中：额度单元格显示行内加载态 */
  loadingBalance: boolean
  /** 当前分钟请求数（来自 useRpm 轮询） */
  rpm: number
  selected: boolean
  onToggleSelect: () => void
  onViewFailureLog: (id: number) => void
  onViewThrottleLog: (id: number) => void
  onViewModels: (id: number) => void
  /** 打开「测试连接」弹窗 */
  onTestConnection: (id: number) => void
  /** 打开「使用详情」用量弹窗 */
  onViewUsage: (id: number) => void
  onViewBalance: (id: number) => void
  onViewDetail: (id: number) => void
  /** 单账号重新查询余额（dashboard 持有 balanceMap，故由其执行） */
  onRefetchBalance: (id: number) => void
}

/** 账号表格行（设计稿 tbody tr）：10 列 = 选择框 / ID / 账号 / 状态 / 套餐 / 额度 / 调用 / RPM / 最后调用 / 操作 */
export function AccountRow({
  state,
  credential,
  sequence,
  balance,
  loadingBalance,
  rpm,
  selected,
  onToggleSelect,
  onViewFailureLog,
  onViewThrottleLog,
  onViewModels,
  onTestConnection,
  onViewUsage,
  onViewBalance,
  onViewDetail,
  onRefetchBalance,
}: AccountRowProps) {
  const { t } = useTranslation()
  const visual = ACCOUNT_STATE_VISUAL[state]
  const label = accountLabel(credential)
  const displayName = credential.nickname || t('credentials.accountFallbackName', { id: credential.id })
  // 消费百分比：支持超额显示真实比例
  const usedPct = balance ? Math.max(0, balance.usagePercentage) : null
  // 已用额度绝对值：优先取 currentUsage（真实已用额度，支持超额），降级使用 usageLimit - remaining
  const usedValue =
    balance && balance.usageLimit > 0
      ? (typeof balance.currentUsage === 'number' && !Number.isNaN(balance.currentUsage)
          ? balance.currentUsage
          : Math.max(0, balance.usageLimit - balance.remaining))
      : null
  // 剩余百分比：进度条按”剩余”语义渲染（越消费越短），超额用完时为 0%
  const remainingPct = usedPct === null ? null : Math.max(0, 100 - Math.min(100, usedPct))
  // 账号级保留底线（与后端口径严格对齐：reservePercent ∈ (0, 100)，reserveCredits > 0）
  const validReservePercent =
    credential.reservePercent !== undefined &&
    Number.isFinite(credential.reservePercent) &&
    credential.reservePercent > 0 &&
    credential.reservePercent < 100
      ? credential.reservePercent
      : null
  const validReserveCredits =
    credential.reserveCredits !== undefined &&
    Number.isFinite(credential.reserveCredits) &&
    credential.reserveCredits > 0
      ? credential.reserveCredits
      : null
  const hasReserve = validReservePercent !== null || validReserveCredits !== null
  const reserveFloor =
    hasReserve && balance && balance.usageLimit > 0
      ? Math.max(
          validReservePercent !== null ? (balance.usageLimit * validReservePercent) / 100 : 0,
          validReserveCredits ?? 0,
        )
      : null
  // 进度条上停用警戒线位置（已用比例上限 = (1 - floor / limit) * 100%）
  const reserveStopPct =
    reserveFloor !== null && balance && balance.usageLimit > 0
      ? Math.max(0, Math.min(100, (1 - reserveFloor / balance.usageLimit) * 100))
      : null
  const reserveParts: string[] = []
  if (validReservePercent !== null) {
    reserveParts.push(`${validReservePercent}%`)
  }
  if (validReserveCredits !== null) {
    reserveParts.push(formatCredits(validReserveCredits))
  }
  const reserveSummary = reserveParts.length > 0 ? reserveParts.join(' · ') : null
  const reserveUsable =
    reserveFloor !== null && balance
      ? credential.disabled && credential.disabledReason === 'quota_limit_reached'
        ? 0
        : Math.max(0, balance.remaining - reserveFloor)
      : null
  const reserveTooltip =
    reserveFloor !== null && reserveUsable !== null
      ? t('credentials.reserveBarTooltip', {
          floor: formatCredits(reserveFloor),
          usable: formatCredits(reserveUsable),
        })
      : reserveSummary
        ? t('credentials.reserveTagTooltip', { rule: reserveSummary })
        : undefined
  const numFmt = localeTag()
  const nowMs = useNowTick()
  const resetCountdown = balance ? formatQuotaResetCountdown(balance.nextResetAt, t, nowMs) : null
  const resetTitle = isValidResetTimestamp(balance?.nextResetAt)
    ? t('credentials.quotaResetAt', { time: new Date(balance.nextResetAt * 1000).toLocaleString(numFmt) })
    : undefined
  // 设计稿对「已禁用」与「从未调用」行的 RPM 显示 —（原型行 968/1007/1046），数字对这两类行无意义
  const rpmIdle = credential.disabled || credential.lastUsedAt === null

  const [showDeleteDialog, setShowDeleteDialog] = useState(false)
  const [showEditDialog, setShowEditDialog] = useState(false)
  const setDisabled = useSetDisabled()
  const resetFailure = useResetFailure()
  const deleteCredential = useDeleteCredential()
  const updateCredential = useUpdateCredential()

  const opFailed = (err: Error) =>
    toast.error(t('credentials.toastOpFailed', { message: extractErrorMessage(err) }))

  const handleToggleDisabled = () => {
    setDisabled.mutate(
      { id: credential.id, disabled: !credential.disabled },
      { onSuccess: res => toast.success(res.message), onError: opFailed },
    )
  }

  // 账号级 thinking adaptive 注入开关：直接切换，成功/失败文案区分开关方向
  const handleToggleThinkingAdaptive = (next: boolean) => {
    updateCredential.mutate(
      { id: credential.id, data: { thinkingAdaptive: next } },
      {
        onSuccess: () =>
          toast.success(t(next ? 'credentials.toggleThinkingAdaptiveOn' : 'credentials.toggleThinkingAdaptiveOff')),
        onError: opFailed,
      },
    )
  }

  const handleReset = () => {
    resetFailure.mutate(credential.id, { onSuccess: res => toast.success(res.message), onError: opFailed })
  }

  const handleDelete = () => {
    deleteCredential.mutate(credential.id, {
      onSuccess: res => {
        toast.success(res.message)
        setShowDeleteDialog(false)
      },
      onError: err => toast.error(t('credentials.toastDeleteFailed', { message: err.message })),
    })
  }

  return (
    // 禁用行降权排除末列：父级 opacity 无法被子元素撤销，故直接不降权操作列，
    // 满足「禁用行整行降权但操作控件保持可点击且不显灰」
    <tr
      className={`${ROW_HOVER} ${
        credential.disabled ? '[&>td:not(:last-child)]:opacity-[.55]' : ''
      }`}
    >
      <td className={CELL}>
        <DataCheckbox
          checked={selected}
          onToggle={onToggleSelect}
          // 用 accountLabel（昵称 → 邮箱 → #ID）而非 displayName：后者无昵称时已含
          // 「账号 #ID」兜底，拼进 selectRow 会读成「选择账号 账号 #12」
          label={t('credentials.selectRow', { name: label })}
        />
      </td>
      <td className={cn(CELL, 'px-1.5')}>
        {/* 展示页内连续序号，真实 ID 悬停可见（参考 codex2api sequence 模式） */}
        <span className="font-mono text-[11.5px] font-medium text-ink-3" title={`ID ${credential.id}`}>
          {String(sequence).padStart(3, '0')}
        </span>
      </td>
      <td className={CELL}>
        {/* .acct：26px 头像 + 昵称行 + 脱敏邮箱行 */}
        <div className="flex min-w-0 items-center gap-2.5">
          <div
            aria-hidden="true"
            className="grid size-7 flex-none place-items-center overflow-hidden rounded-[8px] ring-[0.5px] ring-inset ring-hairline/70"
          >
            <img
              src={`${import.meta.env.BASE_URL}logo-aurora-light.svg`}
              alt=""
              className="size-full object-cover"
            />
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-1.5 text-[12.5px] font-semibold tracking-[-0.01em] text-ink">
              <span className="truncate">{displayName}</span>
              {credential.modelCount != null && (
                <span
                  title={t('credentials.modelCountTooltip')}
                  className="flex-none whitespace-nowrap rounded-[4px] bg-warn-soft px-1 py-px font-mono text-[9.5px] font-semibold tracking-[0.02em] text-warn"
                >
                  {t('credentials.modelCountBadge', { count: credential.modelCount })}
                </span>
              )}
              <span
                title={t('credentials.priorityLabel') + credential.priority}
                className="flex-none rounded-[4px] bg-surface-3/80 px-1 py-px font-mono text-[9.5px] font-semibold tracking-[0.02em] text-ink-3"
              >
                P{credential.priority}
              </span>
            </div>
            <div className="flex min-w-0 items-center gap-1.5">
              <span
                title={credential.email || undefined}
                className="min-w-0 truncate font-mono text-[10.5px] text-ink-3"
              >
                {credential.email || '—'}
              </span>
              {credential.hasProxy && credential.proxyUrl && (
                <span
                  title={t('credentials.proxyLabel', { url: credential.proxyUrl })}
                  className="flex-none rounded-[4px] border border-transparent bg-brand-soft px-[3px] text-[9px] font-semibold tracking-[0.04em] text-brand"
                >
                  PROXY
                </span>
              )}
              {credential.hasProfileArn && (
                <span
                  title={t('credentials.profileArnBadge')}
                  className="flex-none rounded-[4px] border border-transparent px-[3px] text-[9px] font-semibold tracking-[0.04em] text-ink-3"
                >
                  ARN
                </span>
              )}
            </div>
          </div>
        </div>
      </td>
      <td className={CELL}>
        {/* .tag：20px 高 + 5px pip（pip 的 2.5px 外发光已在 ACCOUNT_STATE_VISUAL 里定义） */}
        <span
          className={`inline-flex h-5 items-center gap-[5px] whitespace-nowrap rounded-[6px] border px-[7px] text-[11px] font-semibold ${visual.tagClass}`}
        >
          <span aria-hidden="true" className={`size-[5px] flex-none rounded-full ${visual.pipClass}`} />
          {t(visual.labelKey)}
        </span>
      </td>
      {/* 套餐（设计稿 .plan）：外形取设计稿中性徽标，文字色沿用既有 getSubscriptionColor 分级 */}
      <td className={CELL}>
        {balance?.subscriptionTitle ? (
          <span
            className={`inline-block whitespace-nowrap rounded-[5px] border border-transparent bg-surface-3 px-1.5 py-0.5 text-[10.5px] font-semibold uppercase tracking-[0.03em] ${getSubscriptionColor(balance.subscriptionTitle)}`}
          >
            {balance.subscriptionTitle}
          </span>
        ) : (
          <span className="text-[11.5px] text-ink-3">—</span>
        )}
      </td>
      {/* 消费额度（设计稿 .quota）：已查询 = 已用值/总额 + 已用% + 4px 进度条；未查询 = 文案 + — + 空轨 */}
      <td className={CELL}>
        <div className="flex min-w-[120px] flex-col gap-[5px]">
          <div className="flex items-baseline justify-between gap-2">
            {balance && usedPct !== null ? (
              <>
                <span className="whitespace-nowrap font-mono text-[11.5px] tabular-nums text-ink-2">
                  <b className={`font-semibold ${usedValue !== null && usedValue > balance.usageLimit ? 'text-danger' : 'text-ink'}`}>
                    {usedValue !== null ? formatCredits(usedValue) : '—'}
                  </b> /{' '}
                  {formatCredits(balance.usageLimit)}
                </span>
                <QuotaPercentBadge percent={usedPct} />
              </>
            ) : (
              <>
                <span className="text-[11.5px] text-ink-3">
                  {loadingBalance ? t('credentials.balanceLoading') : t('credentials.balanceNotQueried')}
                </span>
                <span className="font-mono text-[11px] text-ink-3">—</span>
              </>
            )}
          </div>
          <div
            title={reserveTooltip}
            className={`relative flex h-[5px] overflow-hidden rounded-full bg-track ${
              !balance && loadingBalance ? 'animate-pulse' : ''
            }`}
          >
            {remainingPct !== null && (
              <span
                className="block h-full rounded-full transition-all duration-300"
                style={{ width: `${Math.min(100, usedPct ?? 0)}%`, backgroundImage: quotaTone(remainingPct).grad }}
              />
            )}
            {reserveStopPct !== null && (
              <span
                aria-hidden="true"
                className="pointer-events-none absolute top-0 bottom-0 w-[1.5px] bg-warn shadow-[0_0_2px_rgba(0,0,0,0.4)]"
                style={{ left: `${reserveStopPct}%` }}
              />
            )}
          </div>
          {(resetCountdown || reserveSummary) && (
            <div className="flex items-center justify-between gap-2 text-[10px] leading-tight tracking-[0.01em] text-ink-3 tabular-nums">
              <span title={resetTitle} className="truncate whitespace-nowrap">
                {resetCountdown ?? ''}
              </span>
              {reserveSummary && (
                <span
                  title={reserveTooltip}
                  className="flex-none whitespace-nowrap rounded bg-warn-soft px-1 py-px font-mono text-[9.5px] font-medium text-warn"
                >
                  {t('credentials.reserveBadge', { rule: reserveSummary })}
                </span>
              )}
            </div>
          )}
        </div>
      </td>
      {/* 调用（设计稿 .calls 两段）+ 限流第三段：失败与限流 > 0 时可点击进对应日志 */}
      <td className={`${CELL} text-right`}>
        <div className="flex items-center justify-end gap-[9px]">
          <span
            title={t('credentials.successLabel', { count: credential.successCount })}
            className={`font-mono text-[12.5px] font-semibold tabular-nums ${
              credential.successCount > 0 ? 'text-ink' : 'text-ink-3'
            }`}
          >
            {credential.successCount.toLocaleString(numFmt)}
          </span>
          {credential.failureCount > 0 ? (
            <button
              type="button"
              onClick={() => onViewFailureLog(credential.id)}
              title={t('credentials.failureLabel', { count: credential.failureCount })}
              className="rounded-[4px] font-mono text-[11px] font-semibold tabular-nums text-danger hover:underline focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
            >
              {credential.failureCount.toLocaleString(numFmt)}
            </button>
          ) : (
            <span
              title={t('credentials.failureLabel', { count: 0 })}
              className="font-mono text-[11px] tabular-nums text-ink-3"
            >
              0
            </span>
          )}
          {credential.throttleCount > 0 ? (
            <button
              type="button"
              onClick={() => onViewThrottleLog(credential.id)}
              title={t('credentials.throttleLabel', { count: credential.throttleCount })}
              className="rounded-[4px] font-mono text-[11px] font-semibold tabular-nums text-warn hover:underline focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
            >
              {credential.throttleCount.toLocaleString(numFmt)}
            </button>
          ) : (
            <span
              title={t('credentials.throttleLabel', { count: 0 })}
              className="font-mono text-[11px] tabular-nums text-ink-3"
            >
              0
            </span>
          )}
        </div>
      </td>
      {/* RPM（设计稿 .rpm）：0 用次要色，高压值染 danger */}
      <td className={`${CELL} text-right`}>
        <span
          className={`font-mono text-[12.5px] tabular-nums ${
            rpmIdle || rpm === 0
              ? 'font-medium text-ink-3'
              : rpm >= RPM_DANGER
                ? 'font-semibold text-danger'
                : 'font-medium text-brand'
          }`}
        >
          {rpmIdle ? '—' : rpm}
        </span>
      </td>
      {/* 最后调用（设计稿 .when + small）：相对时间主行 + 绝对时间小字 */}
      <td className={CELL}>
        {credential.lastUsedAt ? (
          <span className="whitespace-nowrap text-[11.5px] text-ink-2">
            {formatLastUsed(credential.lastUsedAt, t)}
            <small className="block text-[10px] tracking-[0.01em] text-ink-3">
              {formatAbsolute(new Date(credential.lastUsedAt), t)}
            </small>
          </span>
        ) : (
          <span className="whitespace-nowrap text-[11.5px] text-ink-3">{t('credentials.neverUsed')}</span>
        )}
      </td>
      {/* 操作（设计稿 .rowops）：开关 → 分隔 → 3 个常规图标 → ⋯ 菜单；破坏性操作只在菜单内 */}
      <td className={`${CELL} text-right`}>
        <div className="flex items-center justify-end gap-0">
          {/* 启停按钮（替代原 Switch 滑块）：启用中显示「禁用」（danger 红），禁用后显示「启用」（荧光绿，与禁用对称） */}
          <button
            type="button"
            onClick={handleToggleDisabled}
            disabled={setDisabled.isPending}
            aria-label={t('credentials.toggleEnabled', { name: label })}
            className={
              credential.disabled
                ? 'inline-flex h-[26px] flex-none items-center gap-[4px] rounded-[6px] px-[6px] text-[11.5px] font-medium text-enable transition-colors hover:bg-surface-3 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand disabled:cursor-not-allowed disabled:opacity-50'
                : 'inline-flex h-[26px] flex-none items-center gap-[4px] rounded-[6px] px-[6px] text-[11.5px] font-medium text-danger transition-colors hover:bg-surface-3 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand disabled:cursor-not-allowed disabled:opacity-50'
            }
          >
            <Power className="size-[13px]" strokeWidth={1.7} />
            {credential.disabled ? t('credentials.stateActionEnable') : t('credentials.stateActionDisable')}
          </button>
          <span aria-hidden="true" className="mx-[3px] h-4 w-[0.5px] flex-none bg-hairline" />
          {/* 账号级 thinking adaptive 注入：点击直接切换，图标与颜色显示当前状态 */}
          <button
            type="button"
            disabled={updateCredential.isPending}
            aria-label={t('credentials.toggleThinkingAdaptive')}
            title={t('credentials.toggleThinkingAdaptive')}
            onClick={() => handleToggleThinkingAdaptive(!credential.thinkingAdaptive)}
            className="grid size-[26px] flex-none place-items-center rounded-[6px] text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand disabled:cursor-not-allowed disabled:opacity-50 data-[adaptive=on]:text-brand"
            data-adaptive={credential.thinkingAdaptive ? 'on' : 'off'}
          >
            {credential.thinkingAdaptive ? (
              <Lightbulb className="size-[14px]" strokeWidth={2} />
            ) : (
              <LightbulbOff className="size-[14px]" strokeWidth={1.75} />
            )}
          </button>
          <button
            type="button"
            className={ICON_BTN}
            title={t('credentials.viewUsage')}
            aria-label={t('credentials.viewUsage')}
            onClick={() => onViewUsage(credential.id)}
          >
            <BarChart3 className="size-[15px]" strokeWidth={1.7} />
          </button>
          <button
            type="button"
            className={ICON_BTN}
            title={t('credentials.viewBalance')}
            aria-label={t('credentials.viewBalance')}
            onClick={() => onViewBalance(credential.id)}
          >
            <Wallet className="size-[15px]" strokeWidth={1.7} />
          </button>
          <button
            type="button"
            className={ICON_BTN}
            title={t('credentials.viewLog')}
            aria-label={t('credentials.viewLog')}
            onClick={() => onViewDetail(credential.id)}
          >
            <FileText className="size-[15px]" strokeWidth={1.7} />
          </button>
          <button
            type="button"
            className={ICON_BTN}
            title={t('common.edit')}
            aria-label={t('common.edit')}
            onClick={() => setShowEditDialog(true)}
          >
            <Pencil className="size-[15px]" strokeWidth={1.7} />
          </button>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <button
                type="button"
                className={ICON_BTN}
                title={t('credentials.moreActions')}
                aria-label={t('credentials.moreActions')}
              >
                <MoreHorizontal className="size-[15px]" strokeWidth={1.7} />
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent>
              <DropdownMenuItem onSelect={() => onRefetchBalance(credential.id)}>
                <RefreshCw className="size-[13px]" strokeWidth={1.7} />
                {t('credentials.refetchBalance')}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => onViewFailureLog(credential.id)}>
                <FileText className="size-[13px]" strokeWidth={1.7} />
                {t('credentials.viewFailureLog')}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => onViewThrottleLog(credential.id)}>
                <FileText className="size-[13px]" strokeWidth={1.7} />
                {t('credentials.viewThrottleLog')}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => onViewModels(credential.id)}>
                <Boxes className="size-[13px]" strokeWidth={1.7} />
                {t('credentials.viewModels')}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => onTestConnection(credential.id)}>
                <Plug className="size-[13px]" strokeWidth={1.7} />
                {t('credentials.testConnection')}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              {/* 与旧卡片同条件：失败计数为 0 时不可重置 */}
              <DropdownMenuItem
                onSelect={handleReset}
                disabled={resetFailure.isPending || credential.failureCount === 0}
              >
                <RefreshCw className="size-[13px]" strokeWidth={1.7} />
                {t('credentials.resetFailureCount')}
              </DropdownMenuItem>
              <DropdownMenuItem danger onSelect={() => setShowDeleteDialog(true)}>
                <Trash2 className="size-[13px]" strokeWidth={1.7} />
                {t('common.delete')}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>

        {/* 两个对话框均走 Portal，放在单元格内不影响表格 DOM 结构 */}
        <Dialog open={showDeleteDialog} onOpenChange={setShowDeleteDialog}>
          <DialogContent>
            <DialogHeader>
              <DialogTitle>{t('credentials.confirmDeleteTitle')}</DialogTitle>
              <DialogDescription>{t('credentials.confirmDeleteDesc', { id: credential.id })}</DialogDescription>
            </DialogHeader>
            <DialogFooter>
              <Button
                variant="outline"
                onClick={() => setShowDeleteDialog(false)}
                disabled={deleteCredential.isPending}
              >
                {t('common.cancel')}
              </Button>
              <Button
                variant="destructive"
                onClick={handleDelete}
                disabled={deleteCredential.isPending}
              >
                {t('credentials.confirmDeleteButton')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
        <EditCredentialDialog open={showEditDialog} onOpenChange={setShowEditDialog} credential={credential} />
      </td>
    </tr>
  )
}
