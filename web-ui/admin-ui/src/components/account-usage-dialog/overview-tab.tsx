// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { Activity, Clock3, Gauge, Package, Zap } from 'lucide-react'
import { DailyCreditsTrendChart } from '@/components/daily-credits-trend-chart'
import { formatCompactToken } from '@/lib/locale'
import {
  formatAvgDuration,
  pickTopModel,
  shouldShowTrendEmpty,
  usageRangeToDays,
  type UsageRangeKey,
} from '@/lib/account-usage'
import type { CredentialUsageStats } from '@/types/api'
import { fmtAvg, fmtCredits, fmtCreditsExact, fmtInt, type Translate } from './format'
import { CompactMetric, HighlightStrip, SignalRow } from './primitives'

/** 区间天数：优先服务端 periodDays，缺失时回落前端范围映射 */
function effectiveDays(range: UsageRangeKey, periodDays: number): number {
  return periodDays > 0 ? periodDays : usageRangeToDays(range)
}

/** 左侧：总 Credits 大数 + 三张指标卡 + 积分趋势图 */
function OverviewSummarySection({
  stats,
  range,
  trendPoints,
  t,
}: {
  stats: CredentialUsageStats
  range: UsageRangeKey
  trendPoints: Array<{ date: string; credits: number }>
  t: Translate
}) {
  const totalTokens = stats.totalInputTokens + stats.totalOutputTokens
  const totalCreditsLabel =
    range === 'all'
      ? t('usageDetail.totalCreditsAll')
      : t('usageDetail.totalCreditsDays', { days: effectiveDays(range, stats.periodDays) })
  const showEmpty = shouldShowTrendEmpty(trendPoints, stats.totalRequests)
  return (
    <section className="rounded-xl border border-transparent bg-surface-2 p-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="text-[11.5px] font-medium text-ink-3">{totalCreditsLabel}</div>
          <div
            className="mt-1.5 font-mono text-[36px] font-semibold leading-none tracking-[-.02em] tabular-nums text-ink"
            title={fmtCreditsExact(stats.totalCredits)}
          >
            {fmtCredits(stats.totalCredits)}
          </div>
        </div>
        <div className="flex gap-2">
          <div className="rounded-lg border border-transparent bg-surface px-2.5 py-1.5">
            <div className="text-[10.5px] text-ink-3">{t('usageDetail.totalTokens')}</div>
            <div className="font-mono text-[12px] font-semibold tabular-nums text-ink">
              {formatCompactToken(totalTokens)}
            </div>
          </div>
          <div className="rounded-lg border border-transparent bg-surface px-2.5 py-1.5">
            <div className="text-[10.5px] text-ink-3">{t('usageDetail.requests')}</div>
            <div className="font-mono text-[12px] font-semibold tabular-nums text-ink">
              {fmtInt(stats.totalRequests)}
            </div>
          </div>
        </div>
      </div>

      <div className="mt-4 grid gap-2.5 sm:grid-cols-3">
        <CompactMetric icon={<Zap />} label={t('usageDetail.totalRequests')} value={fmtInt(stats.totalRequests)} />
        <CompactMetric
          icon={<Package />}
          label={t('usageDetail.totalTokens')}
          value={formatCompactToken(totalTokens)}
          detail={t('dailyStats.totalTokensHint', {
            input: formatCompactToken(stats.totalInputTokens),
            output: formatCompactToken(stats.totalOutputTokens),
          })}
        />
        <CompactMetric
          icon={<Clock3 />}
          label={t('usageDetail.avgResponse')}
          value={formatAvgDuration(stats.quality.avgDurationMs, stats.quality.durationSamples)}
        />
      </div>

      <div className="mt-4 border-t-[0.5px] border-hairline pt-3">
        {showEmpty ? (
          <div className="flex h-[120px] items-center justify-center rounded-xl border border-transparent bg-surface text-[12px] text-ink-3">
            {t('usageDetail.trendEmpty')}
          </div>
        ) : (
          <DailyCreditsTrendChart points={trendPoints} />
        )}
      </div>
    </section>
  )
}

/** 右侧：今日概览 + 日均基线 */
function OverviewBaselineSection({
  stats,
  activeDaysText,
  t,
}: {
  stats: CredentialUsageStats
  activeDaysText: string
  t: Translate
}) {
  return (
    <section className="space-y-3">
      <div className="rounded-xl border border-transparent bg-surface-2 p-4">
        <div className="mb-3 flex items-center gap-2">
          <span className="grid size-7 place-items-center rounded-[7px] bg-surface-3 text-ink-3">
            <Activity className="size-[14px]" aria-hidden="true" />
          </span>
          <h4 className="text-[12.5px] font-semibold text-ink">{t('usageDetail.todayOverview')}</h4>
        </div>
        <div className="space-y-2">
          <SignalRow label={t('usageDetail.requests')} value={fmtInt(stats.today.requests)} />
          <SignalRow
            label={t('usageDetail.tokens')}
            value={formatCompactToken(stats.today.inputTokens + stats.today.outputTokens)}
          />
          <SignalRow label={t('usageDetail.todayCredits')} value={fmtCredits(stats.today.credits)} />
        </div>
      </div>
      <div className="rounded-xl border border-transparent bg-surface-2 p-4">
        <div className="mb-3 flex items-center gap-2">
          <span className="grid size-7 place-items-center rounded-[7px] bg-surface-3 text-ink-3">
            <Gauge className="size-[14px]" aria-hidden="true" />
          </span>
          <h4 className="text-[12.5px] font-semibold text-ink">{t('usageDetail.dailyBaseline')}</h4>
        </div>
        <div className="space-y-2">
          <SignalRow label={t('usageDetail.avgDailyCredits')} value={fmtCredits(stats.avgDailyCredits)} />
          <SignalRow label={t('usageDetail.avgDailyRequests')} value={fmtAvg(stats.avgDailyRequests)} />
          <SignalRow label={t('usageDetail.activeDays')} value={activeDaysText} />
        </div>
      </div>
    </section>
  )
}

/** 三张摘要卡：最高 Credits 日 / 最高请求日 / 最高模型（完整日期含年份） */
function OverviewHighlights({
  stats,
  topModel,
  t,
}: {
  stats: CredentialUsageStats
  topModel: ReturnType<typeof pickTopModel>
  t: Translate
}) {
  return (
    <div className="grid gap-3 md:grid-cols-3">
      <HighlightStrip
        label={t('usageDetail.highestCreditsDay')}
        value={stats.highestCreditsDay?.date ?? '-'}
        detail={
          stats.highestCreditsDay
            ? `${fmtCreditsExact(stats.highestCreditsDay.credits)} ${t('usageDetail.creditsUnit')} · ${fmtInt(stats.highestCreditsDay.requests)} ${t('usageDetail.reqUnit')}`
            : '-'
        }
      />
      <HighlightStrip
        label={t('usageDetail.highestRequestDay')}
        value={stats.highestRequestDay?.date ?? '-'}
        detail={
          stats.highestRequestDay
            ? `${fmtInt(stats.highestRequestDay.requests)} ${t('usageDetail.reqUnit')} · ${fmtCreditsExact(stats.highestRequestDay.credits)} ${t('usageDetail.creditsUnit')}`
            : '-'
        }
      />
      <HighlightStrip
        label={t('usageDetail.topModel')}
        value={topModel ? topModel.model : '-'}
        detail={
          topModel
            ? `${fmtInt(topModel.requests)} ${t('usageDetail.reqUnit')} · ${formatCompactToken(topModel.inputTokens + topModel.outputTokens)} ${t('usageDetail.tokUnit')}`
            : '-'
        }
      />
    </div>
  )
}

export function OverviewTab({
  stats,
  range,
  trendPoints,
  topModel,
  t,
}: {
  stats: CredentialUsageStats
  range: UsageRangeKey
  trendPoints: Array<{ date: string; credits: number }>
  topModel: ReturnType<typeof pickTopModel>
  t: Translate
}) {
  const activeDaysText =
    range === 'all'
      ? t('usageDetail.activeDaysAll', { active: stats.activeDays })
      : t('usageDetail.activeDaysOf', {
          active: stats.activeDays,
          days: effectiveDays(range, stats.periodDays),
        })
  return (
    <div className="space-y-4">
      <div className="grid gap-4 lg:grid-cols-[minmax(0,1.25fr)_minmax(260px,0.75fr)]">
        <OverviewSummarySection stats={stats} range={range} trendPoints={trendPoints} t={t} />
        <OverviewBaselineSection stats={stats} activeDaysText={activeDaysText} t={t} />
      </div>
      <OverviewHighlights stats={stats} topModel={topModel} t={t} />
    </div>
  )
}
