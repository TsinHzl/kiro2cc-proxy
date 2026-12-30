// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useTranslation } from 'react-i18next'
import { Activity, BarChart3, MoreHorizontal, Plug, Power, RefreshCw, RotateCcw, Sparkles, Trash2, Timer, Wallet } from 'lucide-react'
import { toast } from '@/lib/toast'
import { CodexIcon } from '@/components/brand-icons'
import { Button } from '@/components/ui/button'
import { CELL, DataCheckbox, ICON_BTN, ROW_HOVER } from '@/components/table-kit'
import { quotaTone } from '@/components/ui/progress'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { confirmDialog } from '@/components/ui/confirm-dialog'
import {
  useDeleteCodexAccount,
  useRefreshCodexAccount,
  useRefreshCodexUsage,
  useResetCodexAccount,
  useSetCodexDisabled,
} from '@/hooks/use-codex'
import { useNowTick } from '@/hooks/use-now-tick'
import { codexLabel, codexStatusVisual, describeCodexSubscription, planLabel, planTone, resetSeconds } from '@/lib/codex'
import { formatCompactToken, formatRequests, localeTag } from '@/lib/locale'
import { formatQuotaResetCountdown } from '@/lib/quota-reset'
import { cn, extractErrorMessage } from '@/lib/utils'
import type { CodexAccount } from '@/types/codex'

/** 单个额度窗口：标签 + 进度条 + 已用百分比 + 重置倒计时 */
function UsageWindow({ label, percent, resetAt }: { label: string; percent: number | null; resetAt: string | null }) {
  const { t } = useTranslation()
  const nowMs = useNowTick()
  const known = percent !== null && Number.isFinite(percent)
  const used = known ? Math.min(100, Math.max(0, percent)) : 0
  const reset = resetAt && Date.parse(resetAt) > nowMs ? formatQuotaResetCountdown(resetSeconds(resetAt), t, nowMs) : null
  return (
    <div className="flex flex-col gap-[3px]">
      <div className="flex items-center gap-1.5">
        <span className="w-[22px] flex-none font-mono text-[10.5px] font-medium text-ink-3">{label}</span>
        <div
          role={known ? 'progressbar' : undefined}
          aria-label={label}
          aria-valuemin={known ? 0 : undefined}
          aria-valuemax={known ? 100 : undefined}
          aria-valuenow={known ? used : undefined}
          className="flex h-[5px] w-[88px] flex-none overflow-hidden rounded-full bg-track"
        >
          {known && (
            <span
              className="block h-full rounded-full transition-all duration-300"
              style={{ width: `${used}%`, backgroundImage: quotaTone(100 - used).grad }}
            />
          )}
        </div>
        <span className="w-[42px] flex-none text-right font-mono text-[11.5px] font-semibold tabular-nums text-ink">
          {known ? `${used.toFixed(1)}%` : '—'}
        </span>
      </div>
      {reset && <span className="pl-[28px] text-[10px] leading-tight text-ink-3 tabular-nums">{reset}</span>}
    </div>
  )
}

export interface CodexAccountRowProps {
  account: CodexAccount
  sequence: number
  selected: boolean
  onToggleSelect: () => void
  onTest: (id: number) => void
  onUsage: (account: CodexAccount) => void
  onBalance: (account: CodexAccount) => void
}

/** Codex 账号表格行：选择框 / 序号 / 账号 / 状态 / 套餐 / 今日 / 请求 / 额度 / 操作 */
export function CodexAccountRow({ account, sequence, selected, onToggleSelect, onTest, onUsage, onBalance }: CodexAccountRowProps) {
  const { t } = useTranslation()
  const nowMs = useNowTick()
  const numFmt = localeTag()
  const todayQuota = account.todayPercent7d != null && Number.isFinite(account.todayPercent7d)
    ? `${account.todayPercent7d.toLocaleString(numFmt, { maximumFractionDigits: 1 })}%`
    : '—'
  const todayLabel = t('codex.todayTitle', {
    requests: account.todayRequests.toLocaleString(numFmt),
    tokens: account.todayTokens.toLocaleString(numFmt),
    quota: todayQuota,
  })
  const label = codexLabel(account)
  const visual = codexStatusVisual(account.status)
  const setDisabled = useSetCodexDisabled()
  const reset = useResetCodexAccount()
  const remove = useDeleteCodexAccount()
  const refreshAccount = useRefreshCodexAccount()
  const refreshUsage = useRefreshCodexUsage()

  const opFailed = (err: unknown) =>
    toast.error(t('credentials.toastOpFailed', { message: extractErrorMessage(err) }))

  const handleToggleDisabled = () =>
    setDisabled.mutate(
      { id: account.id, disabled: !account.disabled },
      { onSuccess: (res) => toast.success(res.message), onError: opFailed },
    )

  const handleRefresh = () =>
    // 有 refresh_token 时先续期再拉额度；仅 access_token 的账号只能拉额度
    (account.atOnly ? refreshUsage : refreshAccount).mutate(account.id, {
      onSuccess: () => toast.success(t('codex.toastRefreshed', { name: label })),
      onError: opFailed,
    })

  const handleDelete = async () => {
    if (!(await confirmDialog(t('codex.confirmDelete', { name: label })))) return
    remove.mutate(account.id, { onSuccess: (res) => toast.success(res.message), onError: opFailed })
  }

  const cooldown =
    account.status === 'rate_limited' && account.cooldownUntil
      ? formatQuotaResetCountdown(resetSeconds(account.cooldownUntil), t, nowMs)
      : null
  const refreshing = refreshAccount.isPending || refreshUsage.isPending
  const subscription = describeCodexSubscription(account.subscriptionExpiresAt, nowMs)
  const resetCredits = account.rateLimitResetCredits ?? 0
  const subscriptionTone: Record<'ok' | 'warn' | 'danger', string> = {
    ok: 'bg-ok-soft text-ok',
    warn: 'bg-warn-soft text-warn',
    danger: 'bg-danger-soft text-danger',
  }

  return (
    <tr className={`${ROW_HOVER} ${account.disabled ? '[&>td:not(:last-child)]:opacity-[.55]' : ''}`}>
      <td className={CELL}>
        <DataCheckbox checked={selected} onToggle={onToggleSelect} label={t('credentials.selectRow', { name: label })} />
      </td>
      <td className={cn(CELL, 'px-1.5')}>
        <span className="font-mono text-[11.5px] font-medium text-ink-3" title={`ID ${account.id}`}>
          {String(sequence).padStart(3, '0')}
        </span>
      </td>
      <td className={CELL}>
        <div className="flex min-w-0 items-center gap-2.5">
          <div
            aria-hidden="true"
            className="grid size-7 flex-none place-items-center overflow-hidden rounded-[8px] ring-[0.5px] ring-inset ring-hairline/70"
          >
            <CodexIcon className="size-full" />
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-1.5 text-[12.5px] font-semibold tracking-[-0.01em] text-ink">
              <span className="truncate" title={account.email || undefined}>
                {label}
              </span>
              {account.atOnly && (
                <span
                  title={t('codex.atOnlyHint')}
                  className="flex-none rounded-[4px] bg-warn-soft px-1 py-px font-mono text-[9.5px] font-semibold tracking-[0.02em] text-warn"
                >
                  AT
                </span>
              )}
            </div>
            <div
              title={account.chatgptAccountId}
              className="truncate font-mono text-[10.5px] text-ink-3"
            >
              {account.chatgptAccountId || '—'}
            </div>
          </div>
        </div>
      </td>
      <td className={CELL}>
        <div className="flex flex-col items-start gap-[3px]" title={account.errorMessage ?? undefined}>
          <span
            className={`inline-flex h-5 items-center gap-[5px] whitespace-nowrap rounded-[6px] border px-[7px] text-[11px] font-semibold ${visual.tagClass}`}
          >
            <span aria-hidden="true" className={`size-[5px] flex-none rounded-full ${visual.pipClass}`} />
            {t(visual.labelKey)}
          </span>
          {cooldown && <span className="whitespace-nowrap text-[10px] leading-tight text-ink-3 tabular-nums">{cooldown}</span>}
        </div>
      </td>
      <td className={CELL}>
        <div className="flex flex-col items-start gap-1">
          <div className="flex flex-wrap items-center gap-1">
            {account.planType ? (
              <span
                className={`inline-block whitespace-nowrap rounded-[5px] border border-transparent px-1.5 py-0.5 text-[10.5px] font-semibold uppercase tracking-[0.03em] ${planTone(account.planType)}`}
              >
                {planLabel(account.planType)}
              </span>
            ) : (
              <span className="text-[11.5px] text-ink-3">—</span>
            )}
            {resetCredits > 0 && (
              <button
                type="button"
                onClick={() => onUsage(account)}
                title={t('codex.resetCreditsBadge', { count: resetCredits })}
                aria-label={t('codex.resetCreditsBadge', { count: resetCredits })}
                className="inline-flex items-center gap-0.5 whitespace-nowrap rounded-[4px] bg-brand-soft px-1 py-px text-[9.5px] font-semibold tabular-nums text-brand transition-colors hover:bg-brand-line focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
              >
                <Timer className="size-2.5" aria-hidden="true" />
                {resetCredits}
              </button>
            )}
          </div>
          {subscription && (
            <span
              className={`inline-flex items-center gap-0.5 whitespace-nowrap rounded-[4px] px-1 py-px text-[9.5px] font-medium tabular-nums ${subscriptionTone[subscription.tone]}`}
              title={t('codex.subscriptionRenews', { date: subscription.date })}
            >
              {t('codex.subscriptionRenews', { date: subscription.date })}
            </span>
          )}
        </div>
      </td>
      <td className={CELL}>
        <Button
          variant="ghost"
          className="inline-grid h-auto grid-cols-[auto_auto] justify-items-start gap-x-2.5 gap-y-0.5 px-1 py-0.5 font-mono text-[11.5px] tabular-nums"
          onClick={() => onUsage(account)}
          title={todayLabel}
          aria-label={todayLabel}
        >
          <span className={`inline-flex items-center gap-1 ${account.todayRequests > 0 ? 'font-semibold text-ink' : 'text-ink-3'}`}>
            <Activity className="size-3 flex-none text-brand" aria-hidden="true" />
            {account.todayRequests.toLocaleString(numFmt)}
            <span className="font-sans text-[10.5px] font-normal text-ink-3">{t('codex.unitRequests')}</span>
          </span>
          <span className={`inline-flex items-center gap-1 ${account.todayTokens > 0 ? 'font-semibold text-ink' : 'text-ink-3'}`}>
            <Sparkles className="size-3 flex-none text-ok" aria-hidden="true" />
            {formatCompactToken(account.todayTokens)}
            <span className="font-sans text-[10.5px] font-normal text-ink-3">{t('codex.unitTokens')}</span>
          </span>
          <span className="col-span-2 inline-flex items-baseline gap-1">
            <span className="font-sans text-[10.5px] font-normal text-ink-3">{t('codex.todayWeekly')}</span>
            <span className="font-semibold text-ink-2">{todayQuota}</span>
          </span>
        </Button>
      </td>
      <td className={`${CELL} text-right`}>
        <div className="flex items-center justify-end gap-[9px]">
          <span
            title={t('codex.successTitle', { count: account.successRequests })}
            className={`font-mono text-[12.5px] font-semibold tabular-nums ${account.successRequests > 0 ? 'text-ink' : 'text-ink-3'}`}
          >
            {formatRequests(account.successRequests)}
          </span>
          <span
            title={t('codex.errorTitle', { count: account.errorRequests })}
            className={`font-mono text-[11px] tabular-nums ${account.errorRequests > 0 ? 'font-semibold text-danger' : 'text-ink-3'}`}
          >
            {formatRequests(account.errorRequests)}
          </span>
          <span
            title={t('codex.rateLimitTitle', { count: account.rateLimitHits })}
            className={`font-mono text-[11px] tabular-nums ${account.rateLimitHits > 0 ? 'font-semibold text-warn' : 'text-ink-3'}`}
          >
            {formatRequests(account.rateLimitHits)}
          </span>
        </div>
      </td>
      <td className={CELL}>
        {account.usage.percent5h === null && account.usage.percent7d === null ? (
          <span className="text-[11.5px] text-ink-3">{t('codex.usageUnknown')}</span>
        ) : (
          <div className="flex min-w-[170px] flex-col gap-1.5">
            {account.usage.percent5h !== null && (
              <UsageWindow label="5h" percent={account.usage.percent5h} resetAt={account.usage.reset5hAt} />
            )}
            {account.usage.percent7d !== null && (
              <UsageWindow label="7d" percent={account.usage.percent7d} resetAt={account.usage.reset7dAt} />
            )}
          </div>
        )}
      </td>
      <td className={`${CELL} text-right`}>
        <div className="flex items-center justify-end gap-0">
          <button
            type="button"
            onClick={handleToggleDisabled}
            disabled={setDisabled.isPending}
            aria-label={t('credentials.toggleEnabled', { name: label })}
            className={`inline-flex h-[26px] flex-none items-center gap-[4px] rounded-[6px] px-[6px] text-[11.5px] font-medium transition-colors hover:bg-surface-3 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand disabled:cursor-not-allowed disabled:opacity-50 ${
              account.disabled ? 'text-enable' : 'text-danger'
            }`}
          >
            <Power className="size-[13px]" strokeWidth={1.7} />
            {account.disabled ? t('credentials.stateActionEnable') : t('credentials.stateActionDisable')}
          </button>
          <button
            type="button"
            className={ICON_BTN}
            title={t('credentials.viewUsage')}
            aria-label={t('credentials.viewUsage')}
            onClick={() => onUsage(account)}
          >
            <BarChart3 className="size-[15px]" strokeWidth={1.7} />
          </button>
          <button
            type="button"
            className={ICON_BTN}
            title={t('codex.viewBalance')}
            aria-label={t('codex.balanceTitle', { id: account.id })}
            aria-haspopup="dialog"
            onClick={() => onBalance(account)}
          >
            <Wallet className="size-[15px]" strokeWidth={1.7} aria-hidden="true" />
          </button>
          <span aria-hidden="true" className="mx-[3px] h-4 w-[0.5px] flex-none bg-hairline" />
          <button
            type="button"
            className={ICON_BTN}
            title={t('codex.refreshAccount')}
            aria-label={t('codex.refreshAccount')}
            disabled={refreshing}
            onClick={handleRefresh}
          >
            <RefreshCw className={`size-[15px] ${refreshing ? 'animate-spin' : ''}`} strokeWidth={1.7} />
          </button>
          <button
            type="button"
            className={ICON_BTN}
            title={t('credentials.testConnection')}
            aria-label={t('credentials.testConnection')}
            onClick={() => onTest(account.id)}
          >
            <Plug className="size-[15px]" strokeWidth={1.7} />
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
              <DropdownMenuItem
                disabled={account.status === 'active' || account.status === 'disabled'}
                onSelect={() =>
                  reset.mutate(account.id, { onSuccess: (res) => toast.success(res.message), onError: opFailed })
                }
              >
                <RotateCcw className="size-[13px]" strokeWidth={1.7} />
                {t('codex.restoreStatus')}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem danger onSelect={handleDelete}>
                <Trash2 className="size-[13px]" strokeWidth={1.7} />
                {t('common.delete')}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </td>
    </tr>
  )
}
