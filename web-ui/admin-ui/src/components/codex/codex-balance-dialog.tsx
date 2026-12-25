import { Activity, Boxes, KeyRound, User, Wallet } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { CopyButton } from '@/components/copy-button'
import { ModalityIcons } from '@/components/modality-icons'
import { Card } from '@/components/ui/card'
import { CardHeader } from '@/components/ui/card-header'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { Progress } from '@/components/ui/progress'
import { useCodexAccountSupportedModels } from '@/hooks/use-codex'
import { useNowTick } from '@/hooks/use-now-tick'
import { codexStatusVisual, planLabel, planTone, resetSeconds } from '@/lib/codex'
import { formatDateTime, formatTokenCount } from '@/lib/locale'
import { formatQuotaResetCountdown } from '@/lib/quota-reset'
import type { CodexAccount } from '@/types/codex'

function date(value?: string | null) {
  return value && Number.isFinite(Date.parse(value)) ? formatDateTime(value) : '—'
}

function Field({ label, value, copy }: { label: string; value?: string | number | null; copy?: string }) {
  const text = typeof value === 'number' ? formatTokenCount(value) : value
  return (
    <div className="min-w-0">
      <dt className="text-[10.5px] text-ink-3">{label}</dt>
      <dd className="flex items-start gap-1 text-[12px] font-medium tabular-nums text-ink">
        <span className="min-w-0 [overflow-wrap:anywhere]">{text || '—'}</span>
        {copy && text && <CopyButton text={text} label={copy} className="-my-1 shrink-0" />}
      </dd>
    </div>
  )
}

function WindowQuota({ label, percent, reset }: { label: string; percent: number | null; reset: string | null }) {
  const { t } = useTranslation()
  const now = useNowTick()
  const used = percent !== null && Number.isFinite(percent) ? Math.min(100, Math.max(0, percent)) : null
  const countdown = reset && Date.parse(reset) > now ? formatQuotaResetCountdown(resetSeconds(reset), t, now) : null
  return (
    <div className="space-y-1.5 text-[11.5px] tabular-nums text-ink-2">
      <div className="flex flex-wrap items-baseline justify-between gap-x-2">
        <span className="font-semibold text-ink">{label}</span>
        <span>{t('credentials.remainingQuotaLabel')}
          <strong className="font-mono text-[17px] text-ink">{used === null ? '—' : `${(100 - used).toFixed(1)}%`}</strong>
        </span>
      </div>
      {used !== null && <Progress className="h-2" value={used} role="progressbar" aria-label={label} aria-valuenow={used} />}
      <div className="flex flex-wrap justify-between gap-x-2">
        <span>{used === null ? t('codex.usageUnknown') : t('credentials.bonusUsedPercent', { percent: used.toFixed(1) })}</span>
        {countdown && <span className="text-brand">{countdown}</span>}
      </div>
      <div>{t('credentials.nextResetLabel')}{date(reset)}</div>
    </div>
  )
}

function QuotaCard({ account }: { account: CodexAccount }) {
  const { t } = useTranslation()
  const { usage, planType, todayPercent7d } = account
  return (
    <Card className="space-y-3 bg-surface p-4">
      <div className="flex items-center gap-2">
        <Wallet className="size-4 shrink-0 text-brand" aria-hidden="true" />
        <span className={`rounded-md px-2 py-0.5 text-[13px] font-semibold uppercase [overflow-wrap:anywhere] ${planTone(planType)}`}>
          {planLabel(planType) || '—'}
        </span>
      </div>
      {Number.isFinite(usage.percent5h) && (
        <WindowQuota label={t('codex.window5h')} percent={usage.percent5h} reset={usage.reset5hAt} />
      )}
      <WindowQuota label={t('codex.window7d')} percent={usage.percent7d} reset={usage.reset7dAt} />
      <dl className="grid grid-cols-2 gap-3 pt-1">
        <Field label={t('codex.todayWeekly')} value={todayPercent7d == null ? null : `${todayPercent7d.toFixed(1)}%`} />
        <Field label={t('codex.quotaUpdated')} value={date(usage.updatedAt)} />
        <Field label={t('codex.resetsLeft')} value={account.rateLimitResetCredits ?? usage.rateLimitResetCredits} />
        <Field label={t('codex.resetsReady')} value={account.applicableResetCredits ?? usage.applicableResetCredits} />
      </dl>
    </Card>
  )
}

function IdentityCards({ account }: { account: CodexAccount }) {
  const { t } = useTranslation()
  return (
    <div className="grid gap-3 sm:grid-cols-2">
      <Card className="min-w-0 space-y-3 bg-surface p-4">
        <CardHeader label={t('credentials.infoGroupIdentity')} icon={<User className="size-3.5" aria-hidden="true" />} />
        <dl className="space-y-2">
          <Field label={t('credentials.emailLabel')} value={account.email} copy={t('credentials.copyEmail')} />
          <Field label={t('codex.accountId')} value={account.chatgptAccountId} copy={t('codex.copyAccountId')} />
          <Field label={t('credentials.createdAtLabel')} value={date(account.createdAt)} />
          <Field label={t('credentials.lastUsedAtLabel')} value={date(account.lastUsedAt)} />
        </dl>
      </Card>
      <Card className="min-w-0 space-y-3 bg-surface p-4">
        <CardHeader label={t('codex.authSubscription')} icon={<KeyRound className="size-3.5" aria-hidden="true" />} />
        <dl className="space-y-2">
          <Field label={t('credentials.authMethodLabel')} value={t(account.atOnly ? 'codex.accessOnly' : 'codex.renewable')} />
          <Field label={t('codex.subscriptionExpiry')} value={date(account.subscriptionExpiresAt)} />
          <Field label={t('credentials.tokenExpiresLabel')} value={date(account.expiresAt)} />
          <Field label={t('codex.lastRefresh')} value={date(account.lastRefreshAt)} />
          <Field label={t('codex.cooldownEnd')} value={date(account.cooldownUntil)} />
        </dl>
      </Card>
    </div>
  )
}

function StatsCard({ account }: { account: CodexAccount }) {
  const { t } = useTranslation()
  return (
    <Card className="space-y-3 bg-surface p-4">
      <CardHeader label={t('credentials.usageStatsTitle')} icon={<Activity className="size-3.5" aria-hidden="true" />} />
      <dl className="grid grid-cols-2 gap-3 sm:grid-cols-3">
        <Field label={t('codex.metricRequestsLabel')} value={account.todayRequests} />
        <Field label={t('codex.metricTokensLabel')} value={account.todayTokens} />
        <Field label={t('logs.totalThrottleCount')} value={account.rateLimitHits} />
        <Field label={t('apiKeys.metricTotalLabel')} value={account.successRequests + account.errorRequests} />
        <Field label={t('codex.metricSuccessPrefix')} value={account.successRequests} />
        <Field label={t('credentials.metricFailPrefix')} value={account.errorRequests} />
        <Field label={t('codex.totalTokens')} value={account.inputTokens + account.outputTokens} />
        <Field label={t('codex.totalInput')} value={account.inputTokens} />
        <Field label={t('codex.totalOutput')} value={account.outputTokens} />
      </dl>
    </Card>
  )
}

function ModelsCard({ accountId }: { accountId: number }) {
  const { t } = useTranslation()
  const { data, isPending, isError } = useCodexAccountSupportedModels(accountId)
  const models = data?.data ?? []
  return (
    <Card className="space-y-3 bg-surface p-4">
      <CardHeader
        label={
          <span className="flex items-center gap-2">
            {t('credentials.modelsSectionTitle')}
            {data && !isError && (
              <span className="rounded-md bg-surface-3 px-1.5 py-0.5 text-[10.5px] tabular-nums text-ink-2">
                {t('credentials.modelCountBadge', { count: models.length })}
              </span>
            )}
          </span>
        }
        icon={<Boxes className="size-3.5" aria-hidden="true" />}
      />
      {isPending ? (
        <p role="status" className="text-[11.5px] text-ink-3">{t('common.loading')}</p>
      ) : isError ? (
        <p role="alert" className="text-[11.5px] text-danger">{t('common.loadFailed')}</p>
      ) : models.length === 0 ? (
        <p className="text-[11.5px] text-ink-3">{t('credentials.modelsSectionEmpty')}</p>
      ) : (
        <ul className="space-y-2">
          {models.map(model => (
            <li key={model.id} className="flex items-center justify-between gap-2">
              <span className="min-w-0 font-mono text-[11.5px] text-ink-2 [overflow-wrap:anywhere]">{model.id}</span>
              <ModalityIcons inputTypes={model.input_types} />
            </li>
          ))}
        </ul>
      )}
    </Card>
  )
}

export function CodexBalanceDialog({ account, onClose }: { account: CodexAccount; onClose: () => void }) {
  const { t } = useTranslation()
  const visual = codexStatusVisual(account.status)
  return (
    <Dialog open onOpenChange={open => { if (!open) onClose() }}>
      <DialogContent className="credential-dialog flex max-h-[90dvh] flex-col gap-0 overflow-hidden rounded-2xl p-0 sm:max-w-[536px] sm:p-0" aria-describedby={undefined}>
        <div className="flex shrink-0 flex-wrap items-center gap-2 border-b-[0.5px] border-hairline py-5 pl-5 pr-12">
          <DialogTitle className="text-[17px] leading-tight">{t('codex.balanceTitle', { id: account.id })}</DialogTitle>
          <span className={`inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 text-[11px] font-medium ${visual.tagClass}`}>
            <span className={`size-1.5 rounded-full ${visual.pipClass}`} aria-hidden="true" />
            {t(visual.labelKey)}
          </span>
        </div>
        <div className="min-h-0 space-y-3 overflow-y-auto p-4 sm:p-5">
          <QuotaCard account={account} />
          <IdentityCards account={account} />
          <StatsCard account={account} />
          <ModelsCard accountId={account.id} />
        </div>
      </DialogContent>
    </Dialog>
  )
}
