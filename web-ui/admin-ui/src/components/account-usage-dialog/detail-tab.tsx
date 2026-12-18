// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useMemo } from 'react'
import { Activity, Clock3, Coins, Cpu, KeyRound } from 'lucide-react'
import { Segmented } from '@/components/toolbar'
import { formatCompactToken } from '@/lib/locale'
import {
  USAGE_METRIC_OPTIONS,
  formatAvgDuration,
  formatRatePercent,
  keyDisplayName,
  sortUsageKeys,
  sortUsageModels,
  usageMetricValue,
  type UsageMetricKey,
} from '@/lib/account-usage'
import type { CredentialUsageStats } from '@/types/api'
import {
  METRIC_LABEL_KEY,
  fmtCreditsExact,
  fmtInt,
  formatMetricValue,
  metricPercent,
  type Translate,
} from './format'
import { CompactMetric, DistributionRow, TokenBar } from './primitives'

interface MetricCarrierItem {
  requests: number
  inputTokens: number
  outputTokens: number
  credits: number
}

/** 指标值的展示文本（tokens 紧凑 / credits / 整数） */
function metricValueText(item: MetricCarrierItem, metric: UsageMetricKey): string {
  return formatMetricValue(usageMetricValue(item, metric), metric)
}

/** 指标副行：另外两个维度的摘要 */
function metricDetailText(item: MetricCarrierItem, metric: UsageMetricKey, t: Translate): string {
  const req = `${fmtInt(item.requests)} ${t('usageDetail.reqUnit')}`
  const tok = `${formatCompactToken(item.inputTokens + item.outputTokens)} ${t('usageDetail.tokUnit')}`
  const credits = `${fmtCreditsExact(item.credits)} ${t('usageDetail.creditsUnit')}`
  if (metric === 'tokens') return `${req} · ${credits}`
  if (metric === 'credits') return `${req} · ${tok}`
  return `${tok} · ${credits}`
}

/** 模型分布 section */
function ModelDistributionSection({
  stats,
  metric,
  onMetricChange,
  t,
}: {
  stats: CredentialUsageStats
  metric: UsageMetricKey
  onMetricChange: (m: UsageMetricKey) => void
  t: Translate
}) {
  const sortedModels = useMemo(() => sortUsageModels(stats.models, metric), [stats.models, metric])
  const modelTotal = useMemo(
    () => sortedModels.reduce((sum, item) => sum + usageMetricValue(item, metric), 0),
    [sortedModels, metric],
  )
  return (
    <section className="rounded-xl border border-transparent bg-surface-2 p-4">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5 text-[11px] text-ink-3">
          <span className="truncate">
            {sortedModels[0] ? t('usageDetail.topModelByMetric', { model: sortedModels[0].model }) : '-'}
          </span>
        </div>
        <div className="flex items-center gap-2">
          <span className="rounded-full bg-surface-3 px-2.5 py-0.5 font-mono text-[11px] font-semibold tabular-nums text-ink-2">
            {formatMetricValue(modelTotal, metric)} {t(METRIC_LABEL_KEY[metric])}
          </span>
          <Segmented<UsageMetricKey>
            value={metric}
            onChange={onMetricChange}
            groupLabel={t('usageDetail.modelDistribution')}
            options={USAGE_METRIC_OPTIONS.map((o) => ({ key: o.key, label: t(o.labelKey) }))}
          />
        </div>
      </div>
      {sortedModels.length === 0 ? (
        <div className="py-8 text-center text-[12px] text-ink-3">{t('usageDetail.noData')}</div>
      ) : (
        <div className="space-y-2">
          {sortedModels.map((m) => (
            <DistributionRow
              key={m.model}
              label={m.model}
              valueText={metricValueText(m, metric)}
              detailText={metricDetailText(m, metric, t)}
              percent={metricPercent(usageMetricValue(m, metric), modelTotal)}
            />
          ))}
        </div>
      )}
    </section>
  )
}

/** Token 构成 section */
function TokenBreakdownSection({ stats, t }: { stats: CredentialUsageStats; t: Translate }) {
  const totalTokens = stats.totalInputTokens + stats.totalOutputTokens
  return (
    <section className="rounded-xl border border-transparent bg-surface-2 p-4">
      <div className="mb-4 flex items-center gap-2">
        <span className="grid size-7 place-items-center rounded-[7px] bg-surface-3 text-ink-3">
          <Cpu className="size-[14px]" aria-hidden="true" />
        </span>
        <h4 className="text-[12.5px] font-semibold text-ink">{t('usageDetail.tokenBreakdown')}</h4>
      </div>
      <div className="space-y-3.5">
        <TokenBar label={t('usageDetail.inputTokens')} value={stats.totalInputTokens} total={totalTokens} />
        <TokenBar label={t('usageDetail.outputTokens')} value={stats.totalOutputTokens} total={totalTokens} />
        <TokenBar label={t('usageDetail.cacheReadTokens')} value={stats.totalCacheReadTokens} total={totalTokens} />
        <TokenBar label={t('usageDetail.thinkingTokens')} value={stats.quality.thinkingTokens} total={totalTokens} />
      </div>
    </section>
  )
}

/** 按 Key 分解 section */
function KeyDistributionSection({
  stats,
  metric,
  onMetricChange,
  t,
}: {
  stats: CredentialUsageStats
  metric: UsageMetricKey
  onMetricChange: (m: UsageMetricKey) => void
  t: Translate
}) {
  const sortedKeys = useMemo(() => sortUsageKeys(stats.byApiKey, metric), [stats.byApiKey, metric])
  const keyTotal = useMemo(
    () => sortedKeys.reduce((sum, item) => sum + usageMetricValue(item, metric), 0),
    [sortedKeys, metric],
  )
  const topKey = sortedKeys[0]
  return (
    <section className="rounded-xl border border-transparent bg-surface-2 p-4">
      <div className="mb-3 flex flex-wrap items-start justify-between gap-2">
        <div className="flex min-w-0 items-start gap-2">
          <span className="grid size-7 shrink-0 place-items-center rounded-[7px] bg-surface-3 text-ink-3">
            <KeyRound className="size-[14px]" aria-hidden="true" />
          </span>
          <div className="min-w-0">
            <h4 className="text-[12.5px] font-semibold text-ink">{t('usageDetail.keyDistribution')}</h4>
            <div className="truncate text-[11px] text-ink-3">
              {topKey
                ? t('usageDetail.topKey', { key: keyDisplayName(topKey, t) })
                : t('usageDetail.keyDistributionDesc')}
            </div>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <span className="rounded-full bg-surface-3 px-2.5 py-0.5 font-mono text-[11px] font-semibold tabular-nums text-ink-2">
            {formatMetricValue(keyTotal, metric)} {t(METRIC_LABEL_KEY[metric])}
          </span>
          {sortedKeys.length > 0 && (
            <span className="rounded-full bg-surface-3 px-2.5 py-0.5 text-[11px] text-ink-2">
              {t('usageDetail.keyCount', { count: sortedKeys.length })}
            </span>
          )}
          <Segmented<UsageMetricKey>
            value={metric}
            onChange={onMetricChange}
            groupLabel={t('usageDetail.keyDistribution')}
            options={USAGE_METRIC_OPTIONS.map((o) => ({ key: o.key, label: t(o.labelKey) }))}
          />
        </div>
      </div>
      {sortedKeys.length === 0 ? (
        <div className="py-6 text-center text-[12px] text-ink-3">{t('usageDetail.keyEmpty')}</div>
      ) : (
        <div className="grid gap-2 sm:grid-cols-2">
          {sortedKeys.map((k) => (
            <DistributionRow
              key={k.apiKeyId}
              label={keyDisplayName(k, t)}
              badge={k.apiKeyMasked}
              valueText={metricValueText(k, metric)}
              detailText={metricDetailText(k, metric, t)}
              percent={metricPercent(usageMetricValue(k, metric), keyTotal)}
            />
          ))}
        </div>
      )}
    </section>
  )
}

/** 底部 KPI 四卡 */
function DetailKpiRow({ stats, t }: { stats: CredentialUsageStats; t: Translate }) {
  const activeDaysText =
    stats.periodDays > 0 ? `${stats.activeDays} / ${stats.periodDays}` : `${stats.activeDays}`
  return (
    <div className="grid gap-2.5 sm:grid-cols-2 lg:grid-cols-4">
      <CompactMetric icon={<Activity />} label={t('usageDetail.activeDays')} value={activeDaysText} />
      <CompactMetric
        icon={<Cpu />}
        label={t('usageDetail.dailyAvgTokens')}
        value={formatCompactToken(stats.avgDailyTokens)}
      />
      <CompactMetric
        icon={<Coins />}
        label={t('usageDetail.cacheHitRate')}
        value={formatRatePercent(stats.cacheHitRate)}
      />
      <CompactMetric
        icon={<Clock3 />}
        label={t('usageDetail.avgResponse')}
        value={formatAvgDuration(stats.quality.avgDurationMs, stats.quality.durationSamples)}
      />
    </div>
  )
}

export function DetailTab({
  stats,
  modelMetric,
  keyMetric,
  onModelMetricChange,
  onKeyMetricChange,
  t,
}: {
  stats: CredentialUsageStats
  modelMetric: UsageMetricKey
  keyMetric: UsageMetricKey
  onModelMetricChange: (m: UsageMetricKey) => void
  onKeyMetricChange: (m: UsageMetricKey) => void
  t: Translate
}) {
  return (
    <div className="space-y-4">
      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_300px]">
        <ModelDistributionSection stats={stats} metric={modelMetric} onMetricChange={onModelMetricChange} t={t} />
        <TokenBreakdownSection stats={stats} t={t} />
      </div>
      <KeyDistributionSection stats={stats} metric={keyMetric} onMetricChange={onKeyMetricChange} t={t} />
      <DetailKpiRow stats={stats} t={t} />
    </div>
  )
}
