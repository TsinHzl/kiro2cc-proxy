import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Activity, Clock, Hash } from 'lucide-react'
import { useNowTick } from '@/hooks/use-now-tick'
import { Card } from '@/components/ui/card'
import { Segmented } from '@/components/toolbar'
import { Ring } from '@/components/metrics'
import { CompactMetric, DistributionRow, HighlightStrip, SignalRow, TokenBar } from '@/components/account-usage-dialog/primitives'
import { fmtInt, fmtAvg, metricPercent } from '@/components/account-usage-dialog/format'
import { formatCost } from '@/components/usage-log-table'
import { formatAvgDuration } from '@/lib/account-usage'
import { formatResetTime } from '@/lib/codex-reset-credits'
import { formatCompactToken } from '@/lib/locale'
import { measure, rank, summarize, tokens, type Metric } from '@/lib/codex-usage'
import type { CodexStats, CodexTotals, CodexUsage } from '@/types/codex'

type Props = { stats: CodexStats }
type OverviewProps = Props & { usage: CodexUsage }
const usd = (n: number) => n > 0 && n < 0.01 ? formatCost(n) : `$${n.toFixed(2)}`
const duration = (q: CodexStats['quality']) => formatAvgDuration(q.avgDurationMs, q.durationSamples)

export function UsageTrend({ rows, title, format, precise = format }: {
  rows: Array<{ date: string; value: number }>
  title: string
  format: (value: number) => string
  precise?: (value: number) => string
}) {
  const { t } = useTranslation()
  const max = Math.max(0, ...rows.map(r => r.value))
  const [focus, setFocus] = useState<string | null>(null)
  const selected = rows.find(r => r.date === focus) ?? rows[rows.length - 1]
  if (!selected) return <p>{t('usageDetail.trendEmpty')}</p>
  return (
    <div className="space-y-2">
      <div className="flex flex-wrap justify-between gap-1 text-[11.5px]">
        <strong>{title}</strong>
        <span className="font-mono tabular-nums">{selected.date} · {format(selected.value)}</span>
      </div>
      <div className="flex h-24 gap-0.5 overflow-x-auto rounded-lg bg-surface-3 p-2">
        {rows.map(r => (
          <button type="button" key={r.date} className="flex h-full min-w-1 max-w-8 flex-1 items-end focus-visible:ring-1 focus-visible:ring-brand"
            aria-label={`${r.date} ${precise(r.value)}`} title={`${r.date} · ${precise(r.value)}`}
            onMouseEnter={() => setFocus(r.date)} onFocus={() => setFocus(r.date)} onClick={() => setFocus(r.date)}>
            <span className={`w-full rounded-t ${selected.date === r.date ? 'bg-brand' : 'bg-ink-2'}`}
              style={{ height: `${metricPercent(r.value, max)}%` }} />
          </button>
        ))}
      </div>
    </div>
  )
}

function Overview({ stats, days, usage }: OverviewProps & { days: number }) {
  const { t } = useTranslation()
  const nowMs = useNowTick()
  const reset5h = formatResetTime(usage.reset5hAt, nowMs)
  const reset7d = formatResetTime(usage.reset7dAt, nowMs)
  const s = summarize(stats)
  const today = stats.history[stats.toDate]
  return <>
    <div className="grid gap-3 md:grid-cols-[3fr_2fr]">
      <Card className="min-w-0 space-y-4 p-4">
        <div><div className="text-xs text-ink-2">{t('codexStats.cost')}</div>
          <strong className="text-4xl tabular-nums tracking-tight" title={formatCost(stats.total.cost)}>{usd(stats.total.cost)}</strong>
        </div>
        <div className="grid gap-2 sm:grid-cols-3">
          <CompactMetric icon={<Activity />} label={t('usageDetail.totalRequests')} value={fmtInt(stats.total.requests)} />
          <CompactMetric icon={<Hash />} label={t('usageDetail.totalTokens')} value={formatCompactToken(tokens(stats.total))} />
          <CompactMetric icon={<Clock />} label={t('usageDetail.avgResponse')} value={duration(stats.quality)} />
        </div>
        <UsageTrend rows={s.trend.map(r => ({ date: r.date, value: r.cost }))}
          title={t('codexStats.trend', { n: s.trend.length })} format={usd} precise={formatCost} />
      </Card>
      <div className="grid gap-3">
        <Card className="space-y-3 p-4">
          <strong>{t('usageDetail.todayOverview')}</strong>
          <SignalRow label={t('usageDetail.requests')} value={fmtInt(today?.requests ?? 0)} />
          <SignalRow label={t('usageDetail.tokens')} value={formatCompactToken(today ? tokens(today) : 0)} />
          <SignalRow label={t('codexStats.cost')} value={usd(today?.cost ?? 0)} />
          {Number.isFinite(usage.percent5h) && (
            <SignalRow label={t('usageDetail.nextReset', { window: '5h' })} value={reset5h ?? '—'} />
          )}
          <SignalRow label={t('usageDetail.nextReset', { window: '7d' })} value={reset7d ?? '—'} />
        </Card>
        <Card className="space-y-3 p-4">
          <strong>{t('usageDetail.dailyBaseline')}</strong>
          <SignalRow label={t('codexStats.avgCost')} value={s.avgCost == null ? '—' : usd(s.avgCost)} />
          <SignalRow label={t('usageDetail.avgDailyRequests')} value={s.avgRequests == null ? '—' : fmtAvg(s.avgRequests)} />
          <SignalRow label={t('usageDetail.activeDays')} value={days ? `${s.active} / ${days}` : fmtInt(s.active)} />
        </Card>
      </div>
    </div>
    <div className="grid gap-3 sm:grid-cols-3">
      <HighlightStrip label={t('codexStats.peakCost')} value={s.peakCost.date} detail={`${usd(s.peakCost.cost)} · ${t('usageDetail.reqCount', { n: fmtInt(s.peakCost.requests) })}`} />
      <HighlightStrip label={t('usageDetail.highestRequestDay')} value={s.peakRequests.date} detail={`${t('usageDetail.reqCount', { n: fmtInt(s.peakRequests.requests) })} · ${usd(s.peakRequests.cost)}`} />
      <HighlightStrip label={t('usageDetail.topModel')} value={s.topModel.model} detail={`${t('usageDetail.reqCount', { n: fmtInt(s.topModel.requests) })} · ${t('usageDetail.tokCount', { n: formatCompactToken(tokens(s.topModel)) })}`} />
    </div>
  </>
}

type Row = CodexTotals & { id: string; label: string; badge?: string | null }
function Distribution({ title, rows }: { title: string; rows: Row[] }) {
  const { t } = useTranslation()
  const [metric, setMetric] = useState<Metric>('requests')
  const sorted = rank(rows, metric)
  const total = rows.reduce((sum, row) => sum + measure(row, metric), 0)
  const share = (r: Row) => metricPercent(measure(r, metric), total)
  return <Card className="min-w-0 space-y-3 p-4">
    <div className="flex flex-wrap items-center justify-between gap-2">
      <strong>{title}</strong>
      <Segmented<Metric> value={metric} onChange={setMetric} groupLabel={title} options={[
        { key: 'requests', label: t('usageDetail.metricRequests') },
        { key: 'tokens', label: t('usageDetail.metricTokens') },
        { key: 'cost', label: t('codexStats.cost') },
      ]} />
    </div>
    {sorted.length > 0 && total > 0 && <div className="flex items-center gap-2">
      <Ring percent={share(sorted[0])}><span className="text-xs">{share(sorted[0]).toFixed(0)}%</span></Ring>
      <span className="truncate" title={sorted[0].label}>{sorted[0].label}</span>
    </div>}
    <div className="max-h-72 space-y-2 overflow-y-auto">
      {sorted.map(row => <DistributionRow key={row.id} label={row.label} badge={row.badge} percent={share(row)}
        valueText={metric === 'cost' ? usd(row.cost) : metric === 'tokens' ? formatCompactToken(tokens(row)) : fmtInt(row.requests)}
        detailText={`${t('usageDetail.reqCount', { n: fmtInt(row.requests) })} · ${t('usageDetail.tokCount', { n: formatCompactToken(tokens(row)) })} · ${usd(row.cost)}`} />)}
    </div>
  </Card>
}

function Detail({ stats }: Props) {
  const { t } = useTranslation()
  const row = stats.total
  const total = tokens(row)
  const s = summarize(stats)
  return <>
    <div className="grid gap-3 md:grid-cols-2">
      <Distribution title={t('usageDetail.modelDistribution')} rows={stats.models.map(m => ({ ...m, id: m.model, label: m.model }))} />
      <Card className="space-y-4 p-4">
        <strong>{t('usageDetail.tokenBreakdown')}</strong>
        <TokenBar label={t('usageDetail.inputTokens')} value={row.inputTokens} total={total} />
        <TokenBar label={t('usageDetail.outputTokens')} value={row.outputTokens} total={total} />
        <TokenBar label={t('usageDetail.thinkingTokens')} value={row.reasoningTokens} total={total} />
        <TokenBar label={t('usageDetail.cacheReadTokens')} value={row.cacheReadTokens} total={total} />
      </Card>
    </div>
    <Distribution title={t('usageDetail.keyDistribution')} rows={stats.byApiKey.map(k => ({
      ...k, id: String(k.apiKeyId), badge: k.masked, label: k.name || (k.apiKeyId ? `#${k.apiKeyId}` : t('usageDetail.mainKey')),
    }))} />
    <Card className="grid gap-3 p-4 sm:grid-cols-2">
      <SignalRow label={t('usageDetail.activeDays')} value={fmtInt(s.active)} />
      <SignalRow label={t('usageDetail.dailyAvgTokens')} value={formatCompactToken(s.avgTokens ?? 0)} />
      <SignalRow label={t('usageDetail.cacheHitRate')} value={row.inputTokens ? `${metricPercent(row.cacheReadTokens, row.inputTokens).toFixed(1)}%` : '—'} />
      <SignalRow label={t('usageDetail.avgResponse')} value={duration(stats.quality)} />
    </Card>
  </>
}

function Quality({ stats }: Props) {
  const { t } = useTranslation()
  const q = stats.quality
  const samples = (count: number) => t('usageDetail.samplesCount', { count: fmtInt(count) })
  const cards = [
    [t('usageDetail.errorRate'), '—', t('codexStats.unknown')],
    [t('codexStats.retries'), q.completedRequests ? fmtInt(stats.retried) : '—', samples(q.completedRequests)],
    [t('usageDetail.avgFirstToken'), formatAvgDuration(q.avgFirstTokenMs, q.firstTokenSamples), samples(q.firstTokenSamples)],
    [t('usageDetail.p95Response'), formatAvgDuration(q.p95DurationMs, q.durationSamples), samples(q.durationSamples)],
    [t('usageDetail.streamShare'), q.completedRequests ? `${q.streamRate.toFixed(1)}%` : '—', samples(q.completedRequests)],
    [t('codexStats.compact'), '—', t('codexStats.unknown')],
  ]
  return <>
    <p className="text-xs text-ink-3">{t('usageDetail.qualityScopeHint')}</p>
    <div className="grid gap-3 sm:grid-cols-3">{cards.map(([label, value, detail]) =>
      <HighlightStrip key={label} label={label} value={value} detail={detail} />)}</div>
  </>
}

export function LocalUsage({ stats, usage, tab, days }: OverviewProps & { tab: 'overview' | 'detail' | 'quality'; days: number }) {
  const { t } = useTranslation()
  if (!stats.total.requests) return <p className="py-12 text-center text-ink-3">{t('usageDetail.noData')}</p>
  if (tab === 'overview') return <Overview stats={stats} days={days} usage={usage} />
  return tab === 'detail' ? <Detail stats={stats} /> : <Quality stats={stats} />
}
