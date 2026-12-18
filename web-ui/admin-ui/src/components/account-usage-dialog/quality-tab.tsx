// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { Activity, Clock3, Cpu, Gauge, Zap } from 'lucide-react'
import { formatCompactToken } from '@/lib/locale'
import {
  errorRateTone,
  formatAvgDuration,
  formatRatePercent,
  latencyTone,
  qualityValueOrDash,
  thinkingShare,
} from '@/lib/account-usage'
import type { CredentialUsageStats } from '@/types/api'
import { fmtInt, type Translate } from './format'
import { QualityCard, type QualityCardProps } from './primitives'

export function QualityTab({ stats, t }: { stats: CredentialUsageStats; t: Translate }) {
  const q = stats.quality
  const attempts = q.completedRequests + q.failedRequests + q.clientAbortedRequests
  const samplesLabel = (n: number) => t('usageDetail.samplesCount', { count: fmtInt(n) })
  const durationLabel = (value: number, samples: number) => ({
    value: qualityValueOrDash(formatAvgDuration(value, samples), samples),
    detail: samplesLabel(samples),
  })
  const cards: QualityCardProps[] = [
    {
      icon: <Activity />,
      label: t('usageDetail.errorRate'),
      value: qualityValueOrDash(formatRatePercent(q.errorRate), attempts),
      detail: `${fmtInt(q.failedRequests)} / ${fmtInt(attempts)} ${t('usageDetail.reqUnit')}`,
      tone: errorRateTone(q.errorRate, attempts),
    },
    {
      icon: <Clock3 />,
      label: t('usageDetail.avgFirstToken'),
      ...durationLabel(q.avgFirstTokenMs, q.firstTokenSamples),
      tone: latencyTone(q.avgFirstTokenMs, q.firstTokenSamples, 2000, 5000),
    },
    {
      icon: <Gauge />,
      label: t('usageDetail.p95Response'),
      ...durationLabel(q.p95DurationMs, q.durationSamples),
      tone: latencyTone(q.p95DurationMs, q.durationSamples, 10000, 30000),
    },
    {
      icon: <Clock3 />,
      label: t('usageDetail.avgResponse'),
      ...durationLabel(q.avgDurationMs, q.durationSamples),
      tone: 'neutral',
    },
    {
      icon: <Zap />,
      label: t('usageDetail.streamShare'),
      value: qualityValueOrDash(formatRatePercent(q.streamRate), q.completedRequests),
      detail: t('usageDetail.ofRequests', {
        count: fmtInt(q.streamRequests),
        total: fmtInt(q.completedRequests),
      }),
      tone: 'neutral',
    },
    {
      icon: <Cpu />,
      label: t('usageDetail.thinkingShare'),
      value: qualityValueOrDash(thinkingShare(q, stats.totalOutputTokens), q.completedRequests),
      detail:
        stats.totalOutputTokens > 0
          ? t('usageDetail.thinkingTokensValue', { value: formatCompactToken(q.thinkingTokens) })
          : samplesLabel(q.completedRequests),
      tone: 'neutral',
    },
  ]
  return (
    <div className="space-y-3">
      <div>
        <h4 className="text-[12.5px] font-semibold text-ink">{t('usageDetail.qualityTitle')}</h4>
        <p className="mt-0.5 text-[11.5px] text-ink-3">{t('usageDetail.qualityScopeHint')}</p>
      </div>
      <div className="grid gap-2.5 sm:grid-cols-2 lg:grid-cols-3">
        {cards.map((card) => (
          <QualityCard key={card.label} {...card} />
        ))}
      </div>
    </div>
  )
}
