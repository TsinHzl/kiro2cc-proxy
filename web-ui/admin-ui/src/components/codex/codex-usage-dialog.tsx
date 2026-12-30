import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useNowTick } from '@/hooks/use-now-tick'
import { useUsageSnapshot } from '@/hooks/use-usage-snapshot'
import { useTranslation } from 'react-i18next'
import { BarChart3, RefreshCw } from 'lucide-react'
import { getCodexStats } from '@/api/codex'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Segmented } from '@/components/toolbar'
import { cstDateString } from '@/components/daily-shared'
import { codexLabel, codexStatusVisual } from '@/lib/codex'
import { rangeSummaryText, usageRangeToDays, USAGE_RANGE_OPTIONS, type UsageRangeKey } from '@/lib/account-usage'
import type { CodexAccount } from '@/types/codex'
import { LocalUsage } from './local-usage'
import { OfficialUsage } from './official-usage'
import { CodexResetCreditsSection } from './codex-reset-credits-section'

type Tab = 'overview' | 'detail' | 'quality' | 'official'
type CodexRange = 'today' | UsageRangeKey
interface Props {
  account: CodexAccount
  onClose: () => void
}

export function CodexUsageDialog({ account, onClose }: Props) {
  const { t } = useTranslation()
  const [tab, setTab] = useState<Tab>('overview')
  const [range, setRange] = useState<CodexRange>('today')
  const today = cstDateString(0, useNowTick())
  const days = range === 'today' ? 1 : usageRangeToDays(range)
  const stats = useQuery({
    queryKey: ['codexStats', account.id, account.createdAt, days, today],
    queryFn: () => getCodexStats(account.id, days),
    retry: false,
  })
  const shown = useUsageSnapshot(account, today, days, stats.data)
  const visual = codexStatusVisual(account.status)
  return (
    <Dialog open onOpenChange={open => { if (!open) onClose() }}>
      <DialogContent
        overlayClassName="backdrop-blur-none"
        className="credential-dialog flex max-h-[90dvh] max-w-[940px] flex-col gap-0 overflow-hidden p-0 sm:p-0"
        aria-describedby={undefined}
      >
        <DialogTitle className="truncate px-5 py-4 pr-12">{t('usageDetail.title')}</DialogTitle>
        <div className="min-h-0 overflow-y-auto bg-surface-2 p-3 sm:p-5">
          <div className="rounded-lg bg-surface shadow-panel">
            <div className="flex flex-wrap items-center justify-between gap-3 p-4">
              <div className="flex min-w-0 flex-1 items-center gap-3">
                <BarChart3 className="size-9 shrink-0 rounded-lg bg-surface-3 p-2" aria-hidden="true" />
                <div className="min-w-0">
                  <div className="truncate font-semibold" title={codexLabel(account)}>{codexLabel(account)}</div>
                  <p className="text-[11.5px] text-ink-3">
                    {range === 'today'
                      ? t(tab === 'official' ? 'codexStats.todayUtc' : 'codexStats.todayLocal')
                      : rangeSummaryText(range, days, t)}
                  </p>
                </div>
              </div>
              <span className={`rounded-md px-2 py-1 text-[11px] ${visual.tagClass}`}>{t(visual.labelKey)}</span>
            </div>
            <div className="flex flex-wrap items-center justify-between gap-2 px-4 pb-4">
              <Segmented<Tab> groupLabel={t('usageDetail.tabGroupLabel')} value={tab} onChange={setTab} options={[
                { key: 'overview', label: t('usageDetail.tabOverview') },
                { key: 'detail', label: t('usageDetail.tabDetail') },
                { key: 'quality', label: t('usageDetail.tabQuality') },
                { key: 'official', label: t('codexStats.official') },
              ]} />
              <Segmented<CodexRange> groupLabel={t('usageDetail.rangeLabel')} value={range} onChange={setRange}
                options={[
                  { key: 'today', label: t('dailyStats.rangeToday') },
                  ...USAGE_RANGE_OPTIONS.map(o => ({ key: o.key, label: t(o.labelKey) })),
                ]} />
            </div>
            <div className="space-y-3 px-4 pb-4">
              {tab === 'official' ? <OfficialUsage account={account} days={days} /> : <>
              <div className="flex items-center justify-between gap-2 text-[11.5px] text-ink-3">
                <span role="status">
                  {shown && stats.isError ? t('dailyStats.totalsRefreshFailed')
                    : shown && stats.isPending ? t('codexStats.switching')
                    : t('codexStats.local')}
                </span>
                <Button size="icon" variant="ghost" disabled={stats.isFetching} aria-label={t('common.refresh')} onClick={() => void stats.refetch()}>
                  <RefreshCw className={stats.isFetching ? 'animate-spin' : ''} aria-hidden="true" />
                </Button>
              </div>
              {shown ? <LocalUsage stats={shown.data} usage={account.usage} tab={tab} days={shown.days} />
                : t(stats.isError ? 'common.loadFailed' : 'common.loading')}
              </>}
            </div>
          </div>
          <div className="mt-3">
            <CodexResetCreditsSection account={account} />
          </div>
        </div>
      </DialogContent>
    </Dialog>
  )
}
