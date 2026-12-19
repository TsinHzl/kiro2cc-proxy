import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { RefreshCw } from 'lucide-react'
import { getOfficialHistory } from '@/api/codex'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { DistributionRow, HighlightStrip, SignalRow } from '@/components/account-usage-dialog/primitives'
import { fmtInt, metricPercent } from '@/components/account-usage-dialog/format'
import { formatCost } from '@/components/usage-log-table'
import { cycleEstimate, splitTotals } from '@/lib/codex-usage'
import { formatCompactToken } from '@/lib/locale'
import type { CodexAccount, OfficialHistory } from '@/types/codex'
import { CostTrend } from './local-usage'

function Breakdown({ title, items, divisor }: { title: string; items: [string, number][]; divisor?: number }) {
  const { t } = useTranslation()
  const total = items.reduce((n, [, value]) => n + value, 0)
  return <Card className="min-w-0 space-y-2 p-4">
    <strong>{title}</strong>
    {!items.length && <p>{t('codexStats.unavailable')}</p>}
    {items.map(([label, value]) => <DistributionRow key={label} label={label}
      valueText={divisor ? formatCost(value / divisor) : fmtInt(value)}
      detailText={divisor ? `${value.toFixed(2)} credits` : t('codexStats.turns')}
      percent={metricPercent(value, total)} />)}
  </Card>
}

function History({ data, account }: { data: OfficialHistory; account: CodexAccount }) {
  const { t } = useTranslation()
  const { rows, creditsPerUsd } = data
  if (!rows.length) return <p className="py-8 text-center">{t('codexStats.unavailable')}</p>
  const cycle = cycleEstimate(data, account.usage, Date.now())
  const credits = rows.reduce((n, r) => n + r.credits, 0)
  const sum = (field: 'tokens' | 'turns') => rows.some(r => r[field] == null) ? '—'
    : formatCompactToken(rows.reduce((n, r) => n + (r[field] ?? 0), 0))
  const models = splitTotals(rows, 'models')
  const active = rows.filter(r => r.credits > 0 || r.turns || r.tokens)
  return <>
    <p className="text-xs text-ink-2">{rows[0].date} — {rows[rows.length - 1].date} · UTC · {t('codexStats.days', { n: rows.length })}</p>
    {rows.some(r => !r.settled) && <p className="text-xs text-warn">{t('codexStats.unsettled')}</p>}
    <div className="grid gap-3 sm:grid-cols-3">
      <HighlightStrip label={t('codexStats.converted')} value={formatCost(credits / creditsPerUsd)} detail={`${credits.toFixed(2)} credits`} />
      <HighlightStrip label={t('usageDetail.totalTokens')} value={sum('tokens')} detail={t('codexStats.workspace')} />
      <HighlightStrip label={t('codexStats.turns')} value={sum('turns')} detail={t('codexStats.workspace')} />
    </div>
    <Card className="space-y-3 p-4">
      <SignalRow label={t('codexStats.week')} value={account.usage.percent7d == null ? '—' : `${account.usage.percent7d}%`} />
      <SignalRow label={t('codexStats.used')} value={cycle ? formatCost(cycle.used) : '—'} />
      <SignalRow label={t('codexStats.limit')} value={cycle ? formatCost(cycle.estimate) : '—'} />
      {cycle?.uncertain && <p className="text-xs text-warn">{t('codexStats.uncertain')}</p>}
      <CostTrend rows={active.map(r => ({ date: r.date, cost: r.credits / creditsPerUsd }))} />
    </Card>
    {rows.some(r => r.credits > 0 && !Object.keys(r.models).length) &&
      <p className="text-xs text-warn">{t('codexStats.partial')}</p>}
    <div className="grid gap-3 md:grid-cols-2">
      <Breakdown title={t('codexStats.clients')} items={splitTotals(rows, 'clients')} divisor={creditsPerUsd} />
      <Breakdown title={models.length ? t('codexStats.modelCost') : t('codexStats.modelTurns')}
        items={models.length ? models : splitTotals(rows, 'modelTurns')} divisor={models.length ? creditsPerUsd : undefined} />
    </div>
    <details><summary className="cursor-pointer">{t('codexStats.byDay')}</summary>
      {rows.map(row => <SignalRow key={row.date} label={`${row.date}${row.settled ? '' : ' *'}`}
        value={`${formatCost(row.credits / creditsPerUsd)} · ${row.tokens == null ? '—' : formatCompactToken(row.tokens)} tok`} />)}
    </details>
  </>
}

export function OfficialUsage({ account, days }: { account: CodexAccount; days: number }) {
  const { t } = useTranslation()
  const query = useQuery({
    queryKey: ['codexOfficial', account.id, account.createdAt, days],
    queryFn: () => getOfficialHistory(account.id, days),
    retry: false,
    staleTime: 60000,
    refetchOnReconnect: false,
  })
  return <>
    <div className="flex items-center justify-between gap-2 text-xs text-ink-3">
      {t('codexStats.scope')}
      <Button size="sm" variant="outline" disabled={query.isFetching} onClick={() => void query.refetch()}>
        <RefreshCw aria-hidden="true" className={query.isFetching ? 'animate-spin' : ''} />{t('common.refresh')}
      </Button>
    </div>
    {query.isPending && <p>{t('common.loading')}</p>}
    {query.isError && <p role="alert" className="text-danger">{t('codexStats.failed')}</p>}
    {query.data && <History data={query.data} account={account} />}
  </>
}
