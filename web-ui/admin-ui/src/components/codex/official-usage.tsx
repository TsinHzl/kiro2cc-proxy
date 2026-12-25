import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { ChevronDown, RefreshCw } from 'lucide-react'
import { getOfficialHistory } from '@/api/codex'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { DistributionRow, HighlightStrip, SignalRow } from '@/components/account-usage-dialog/primitives'
import { fmtInt, metricPercent } from '@/components/account-usage-dialog/format'
import { cycleEstimate, officialCredits, officialRows, officialSummary, officialUsd, splitClientTotals, splitTotals, unpriced } from '@/lib/codex-usage'
import { useNowTick } from '@/hooks/use-now-tick'
import { useUsageSnapshot } from '@/hooks/use-usage-snapshot'
import { formatCompactToken } from '@/lib/locale'
import type { CodexAccount, OfficialHistory } from '@/types/codex'
import { UsageTrend } from './local-usage'

function Breakdown({ title, items, divisor }: { title: string; items: [string, number][]; divisor?: number }) {
  const { t } = useTranslation()
  const total = items.reduce((n, [, value]) => n + value, 0)
  return <Card className="min-w-0 space-y-2 p-4">
    <strong>{title}</strong>
    {!items.length && <p>{t('codexStats.unavailable')}</p>}
    {items.map(([label, value]) => <DistributionRow key={label} label={label}
      valueText={divisor ? officialUsd(value / divisor) : fmtInt(value)}
      detailText={divisor ? officialCredits(value) : t('codexStats.turns')}
      percent={metricPercent(value, total)} />)}
  </Card>
}

function ClientBreakdown({ rows, creditsPerUsd }: { rows: OfficialHistory['rows']; creditsPerUsd: number }) {
  const { t } = useTranslation()
  const clients = splitClientTotals(rows)
  const total = clients.reduce((n, c) => n + c.turns, 0)
  return <Card className="min-w-0 space-y-2 p-4">
    <strong>{t('codexStats.clients')}</strong>
    {!clients.length && <p>{t('codexStats.unavailable')}</p>}
    {clients.map(client => <DistributionRow key={client.client} label={client.client}
      valueText={`${fmtInt(client.turns)} ${t('codexStats.clientTurnUnit')}`}
      detailText={`${officialUsd(client.credits / creditsPerUsd)} · ${officialCredits(client.credits)}`}
      percent={metricPercent(client.turns, total)} />)}
  </Card>
}

function History({ data, account, todayUtc }: { data: OfficialHistory; account: CodexAccount; todayUtc?: string }) {
  const { t } = useTranslation()
  const [byDayOpen, setByDayOpen] = useState(false)
  const { creditsPerUsd } = data
  const rows = officialRows(data.rows, todayUtc)
  if (!rows.length) return <p className="py-8 text-center">{t('codexStats.unavailable')}</p>
  const cycle = cycleEstimate(data, account.usage, Date.now())
  const { credits, incomplete, metric } = officialSummary(rows)
  const sum = (field: 'tokens' | 'turns') => rows.some(r => r[field] == null) ? '—'
    : formatCompactToken(rows.reduce((n, r) => n + (r[field] ?? 0), 0))
  const models = splitTotals(rows, 'models')
  const trend = rows.filter(r => (r[metric] ?? 0) > 0).map(r => ({
    date: r.date, value: metric === 'credits' ? r.credits / creditsPerUsd : r[metric] ?? 0,
  }))
  const trendTitle = metric === 'credits' ? 'codexStats.trend'
    : metric === 'tokens' ? 'codexStats.tokenTrend' : 'codexStats.turnTrend'
  return <>
    <p className="text-xs text-ink-2">{todayUtc ?? `${rows[0].date} — ${rows[rows.length - 1].date}`} · UTC · {t('codexStats.days', { n: rows.length })}</p>
    {rows.some(r => !r.settled) && <p className="text-xs text-warn">{t('codexStats.unsettled')}</p>}
    <div className="grid gap-3 sm:grid-cols-3">
      <HighlightStrip label={t('codexStats.converted')}
        value={incomplete && !credits ? '—' : officialUsd(credits / creditsPerUsd)}
        detail={officialCredits(credits)} />
      <HighlightStrip label={t('usageDetail.totalTokens')} value={sum('tokens')} detail={t('codexStats.workspace')} />
      <HighlightStrip label={t('codexStats.turns')} value={sum('turns')} detail={t('codexStats.workspace')} />
    </div>
    {incomplete && credits > 0 && <p className="text-xs text-warn">
      {t('codexStats.partialCredits')}
    </p>}
    <Card className="space-y-3 p-4">
      <SignalRow label={t('codexStats.week')} value={account.usage.percent7d == null ? '—' : `${account.usage.percent7d}%`} />
      <SignalRow label={t('codexStats.used')} value={cycle ? officialUsd(cycle.used) : '—'} />
      <SignalRow label={t('codexStats.limit')} value={cycle ? officialUsd(cycle.estimate) : '—'} />
      {cycle?.uncertain && <p className="text-xs text-warn">{t('codexStats.uncertain')}</p>}
      <UsageTrend rows={trend} title={t(trendTitle, { n: trend.length })}
        format={metric === 'credits' ? officialUsd : metric === 'tokens' ? formatCompactToken : fmtInt}
        precise={metric === 'credits' ? officialUsd : fmtInt} />
    </Card>
    {rows.some(r => r.credits > 0 && !Object.keys(r.models).length) &&
      <p className="text-xs text-warn">{t('codexStats.partial')}</p>}
    <div className="grid gap-3 md:grid-cols-2">
      <ClientBreakdown rows={rows} creditsPerUsd={creditsPerUsd} />
      <Breakdown title={models.length ? t('codexStats.modelCost') : t('codexStats.modelTurns')}
        items={models.length ? models : splitTotals(rows, 'modelTurns')} divisor={models.length ? creditsPerUsd : undefined} />
    </div>
    <div>
      <div className="flex">
        <button
          type="button"
          onClick={() => setByDayOpen((open) => !open)}
          aria-expanded={byDayOpen}
          className="flex items-center gap-1.5 rounded-[6px] text-left text-[12.5px] font-semibold text-ink transition-colors hover:bg-surface-3 hover:text-brand focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
        >
          <ChevronDown
            className={`size-[14px] flex-none text-ink-3 transition-transform ${byDayOpen ? '' : '-rotate-90'}`}
            strokeWidth={1.8}
            aria-hidden="true"
          />
          {t('codexStats.byDay')}
        </button>
      </div>
      {byDayOpen && (
        <div className="mt-2 space-y-2">
          {[...rows].sort((a, b) => b.date.localeCompare(a.date)).map(row => {
            const tokens = row.tokens == null ? '—' : formatCompactToken(row.tokens)
            const tokenText = t('usageDetail.tokCount', { n: tokens })
            const value = unpriced(row) ? tokenText : `${officialUsd(row.credits / creditsPerUsd)} · ${tokenText}`
            return <SignalRow key={row.date} label={`${row.date}${row.settled ? '' : ' *'}`} value={value} />
          })}
        </div>
      )}
    </div>
  </>
}

export function OfficialUsage({ account, days }: { account: CodexAccount; days: number }) {
  const { t } = useTranslation()
  const utcDate = new Date(useNowTick()).toISOString().slice(0, 10)
  const historyDays = days === 1 ? 7 : days
  const query = useQuery({
    queryKey: ['codexOfficial', account.id, account.createdAt, historyDays, utcDate],
    queryFn: () => getOfficialHistory(account.id, historyDays),
    retry: false,
    staleTime: 60000,
    refetchOnReconnect: false,
  })
  const shown = useUsageSnapshot(account, utcDate, days, query.data)
  return <>
    <div className="flex items-center justify-between gap-2 text-xs text-ink-3">
      <span role="status">
        {t(shown && query.isPending ? 'codexStats.switching' : 'codexStats.scope')}
      </span>
      <Button size="sm" variant="outline" disabled={query.isFetching} onClick={() => void query.refetch()}>
        <RefreshCw aria-hidden="true" className={query.isFetching ? 'animate-spin' : ''} />{t('common.refresh')}
      </Button>
    </div>
    {!shown && query.isPending && <p>{t('common.loading')}</p>}
    {query.isError && <p role="alert" className="text-danger">{t('codexStats.failed')}</p>}
    {shown && <History data={shown.data} account={account} todayUtc={shown.days === 1 ? shown.date : undefined} />}
  </>
}
