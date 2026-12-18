// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  Activity,
  BarChart3,
  Clock3,
  Coins,
  Cpu,
  Gauge,
  KeyRound,
  Loader2,
  Package,
  RefreshCw,
  Zap,
} from 'lucide-react'
import {
  Dialog,
  DialogContent,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Segmented } from '@/components/toolbar'
import { DailyCreditsTrendChart } from '@/components/daily-credits-trend-chart'
import { useCredentialUsageStats } from '@/hooks/use-credentials'
import { ACCOUNT_STATE_VISUAL, type AccountStateFor } from '@/lib/account-state'
import { formatCompactToken, formatTokenCount, localeTag } from '@/lib/locale'
import { extractErrorMessage } from '@/lib/utils'
import {
  USAGE_METRIC_OPTIONS,
  USAGE_RANGE_OPTIONS,
  buildAllRangePoints,
  buildUsageDayWindow,
  errorRateTone,
  formatAvgDuration,
  formatRatePercent,
  jumpRangeForLogs,
  keyDisplayName,
  latencyTone,
  pickTopModel,
  qualityValueOrDash,
  rangeSummaryText,
  shouldShowTrendEmpty,
  sortUsageKeys,
  sortUsageModels,
  thinkingShare,
  usageMetricValue,
  usageRangeToDays,
  type LogJumpRange,
  type QualityTone,
  type UsageMetricKey,
  type UsageRangeKey,
} from '@/lib/account-usage'
import type { CredentialStatusItem, CredentialUsageStats } from '@/types/api'

interface AccountUsageDialogProps {
  credentialId: number | null
  credential: CredentialStatusItem | null
  stateFor: AccountStateFor
  open: boolean
  onOpenChange: (open: boolean) => void
  onViewLogs: (credentialId: number, range: LogJumpRange) => void
}

type UsageTab = 'overview' | 'detail' | 'quality'

const METRIC_LABEL_KEY: Record<UsageMetricKey, string> = {
  requests: 'usageDetail.metricRequests',
  tokens: 'usageDetail.metricTokens',
  cost: 'usageDetail.metricCost',
}

/** 卡片内单行指标 */
function SignalRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-center justify-between gap-3">
      <span className="truncate text-[12px] text-ink-2">{label}</span>
      <span className="shrink-0 font-mono text-[12.5px] font-semibold tabular-nums text-ink">{value}</span>
    </div>
  )
}

/** 紧凑指标卡（带图标与标签） */
function CompactMetric({
  icon,
  label,
  value,
  detail,
}: {
  icon: React.ReactNode
  label: string
  value: string
  detail?: string
}) {
  return (
    <div className="rounded-xl border border-transparent bg-surface-2 px-3.5 py-3">
      <div className="mb-1.5 flex items-center gap-1.5 text-ink-3">
        <span className="[&>svg]:size-[13px]">{icon}</span>
        <span className="truncate text-[11px] font-medium">{label}</span>
      </div>
      <div className="truncate font-mono text-[18px] font-semibold leading-tight tabular-nums text-ink" title={value}>
        {value}
      </div>
      {detail && (
        <div className="mt-1 truncate text-[11px] text-ink-3" title={detail}>
          {detail}
        </div>
      )}
    </div>
  )
}

/** 摘要条（最高费用日 / 最高请求日 / 最高模型） */
function HighlightStrip({ label, value, detail }: { label: string; value: string; detail: string }) {
  return (
    <div className="rounded-xl border border-transparent bg-surface-2 px-3.5 py-3">
      <div className="text-[10.5px] font-semibold uppercase tracking-[.07em] text-ink-3">{label}</div>
      <div className="mt-1.5 truncate text-[15px] font-semibold text-ink" title={value}>{value}</div>
      <div className="mt-1 truncate text-[11.5px] text-ink-3" title={detail}>{detail}</div>
    </div>
  )
}

/** 进度条行（模型分布 / 按 Key 分解共用） */
function DistributionRow({
  label,
  badge,
  valueText,
  detailText,
  percent,
}: {
  label: string
  badge?: string | null
  valueText: string
  detailText: string
  percent: number
}) {
  return (
    <div className="rounded-xl border border-transparent bg-surface-2 px-3 py-2.5">
      <div className="mb-1.5 flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <span className="truncate text-[12.5px] font-medium text-ink" title={label}>{label}</span>
          {badge && (
            <span className="shrink-0 rounded-[4px] bg-surface-3 px-1.5 py-px font-mono text-[10px] text-ink-3">
              {badge}
            </span>
          )}
        </div>
        <span className="shrink-0 font-mono text-[11.5px] tabular-nums text-ink-3">{percent.toFixed(1)}%</span>
      </div>
      <div className="h-[5px] overflow-hidden rounded-full bg-track">
        <div
          className="h-full rounded-full bg-brand transition-all duration-300"
          style={{ width: `${Math.min(100, Math.max(0, percent))}%` }}
        />
      </div>
      <div className="mt-1.5 flex items-center justify-between gap-2 text-[11px] text-ink-3">
        <span className="shrink-0 font-mono font-semibold tabular-nums text-ink-2">{valueText}</span>
        <span className="truncate text-right">{detailText}</span>
      </div>
    </div>
  )
}

/** Token 构成进度条 */
function TokenBar({ label, value, total }: { label: string; value: number; total: number }) {
  const percent = total > 0 ? Math.min(100, Math.max(0, (value / total) * 100)) : 0
  return (
    <div>
      <div className="mb-1 flex items-center justify-between gap-2 text-[12px]">
        <span className="text-ink-2">{label}</span>
        <span className="font-mono font-semibold tabular-nums text-ink" title={formatTokenCount(value)}>
          {formatCompactToken(value)}
        </span>
      </div>
      <div className="h-[6px] overflow-hidden rounded-full bg-track">
        <div className="h-full rounded-full bg-brand" style={{ width: `${percent}%` }} />
      </div>
    </div>
  )
}

const TONE_CLASS: Record<QualityTone, { box: string; value: string; icon: string }> = {
  ok: { box: 'bg-ok-soft', value: 'text-ok', icon: 'bg-ok-soft text-ok' },
  warn: { box: 'bg-warn-soft', value: 'text-warn', icon: 'bg-warn-soft text-warn' },
  danger: { box: 'bg-danger-soft', value: 'text-danger', icon: 'bg-danger-soft text-danger' },
  neutral: { box: 'bg-surface-2', value: 'text-ink', icon: 'bg-surface-3 text-ink-3' },
}

/** 质量指标卡片（档位着色） */
function QualityCard({
  icon,
  label,
  value,
  detail,
  tone,
}: {
  icon: React.ReactNode
  label: string
  value: string
  detail: string
  tone: QualityTone
}) {
  const cls = TONE_CLASS[tone]
  return (
    <div className={`rounded-xl border border-transparent px-3.5 py-3 ${cls.box}`}>
      <div className="mb-2 flex items-center justify-between gap-2">
        <span className={`grid size-7 place-items-center rounded-[7px] [&>svg]:size-[14px] ${cls.icon}`}>
          {icon}
        </span>
        <span className="truncate text-[11px] font-medium text-ink-2">{label}</span>
      </div>
      <div className={`truncate font-mono text-[20px] font-semibold leading-tight tabular-nums ${cls.value}`}>
        {value}
      </div>
      <div className="mt-1 truncate text-[11px] text-ink-3" title={detail}>{detail}</div>
    </div>
  )
}

/** 账户用量详情弹窗：概览 / 明细 / 质量三 Tab + 7/30/90/全部范围切换 */
export function AccountUsageDialog({
  credentialId,
  credential,
  stateFor,
  open,
  onOpenChange,
  onViewLogs,
}: AccountUsageDialogProps) {
  const { t } = useTranslation()
  const [range, setRange] = useState<UsageRangeKey>('30')
  const [tab, setTab] = useState<UsageTab>('overview')
  const [modelMetric, setModelMetric] = useState<UsageMetricKey>('requests')
  const [keyMetric, setKeyMetric] = useState<UsageMetricKey>('requests')

  const days = usageRangeToDays(range)
  const { data: stats, isLoading, isError, error, refetch, isFetching } = useCredentialUsageStats(
    open ? credentialId : null,
    days,
    open,
  )

  const displayName = credential
    ? credential.nickname || credential.email || t('credentials.accountFallbackName', { id: credential.id })
    : t('credentials.accountFallbackName', { id: credentialId ?? 0 })
  const stateVisual = credential ? ACCOUNT_STATE_VISUAL[stateFor(credential)] : null
  const numFmt = localeTag()
  const fmtInt = (n: number) => Math.round(Number(n || 0)).toLocaleString(numFmt)
  const fmtCost = (n: number) => {
    const v = Number(n || 0)
    return `$${v >= 1 ? v.toFixed(2) : v.toFixed(4)}`
  }
  const fmtCostExact = (n: number) => `$${Number(n || 0).toFixed(4)}`

  const trendPoints = useMemo(() => {
    if (!stats) return []
    if (range === 'all') return buildAllRangePoints(stats.history)
    return buildUsageDayWindow(stats.history, days, stats.fromDate)
  }, [stats, range, days])

  const handleRangeChange = (next: UsageRangeKey) => {
    setRange(next)
  }

  const handleViewLogs = () => {
    if (credentialId === null) return
    if (!stats && range === 'all') return
    const mapped = jumpRangeForLogs(range, stats ?? null, cstToday(), cstDaysAgo)
    if (!mapped) return
    onViewLogs(credentialId, mapped)
  }

  const topModel = stats ? pickTopModel(stats.models) : null

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="credential-dialog flex max-h-[90vh] flex-col overflow-hidden gap-0 rounded-2xl border-transparent bg-glass-pop p-0 sm:max-w-[960px] sm:p-0">
        {/* 顶栏：账号标识 + 状态徽章 + 查看日志 */}
        <div className="flex shrink-0 flex-wrap items-center gap-3 border-b-[0.5px] border-hairline px-[22px] py-4">
          <div className="grid size-10 shrink-0 place-items-center rounded-[10px] bg-surface-3 text-ink-2">
            <BarChart3 className="size-[18px]" strokeWidth={1.8} aria-hidden="true" />
          </div>
          <div className="min-w-0 flex-1">
            <DialogTitle className="truncate text-[15px] font-semibold tracking-tight text-ink">
              {t('usageDetail.title', { name: displayName })}
            </DialogTitle>
            <div className="mt-0.5 truncate text-[11.5px] text-ink-3">
              {stats ? rangeSummaryText(range, stats.periodDays, t) : t('common.loading')}
              {isFetching && !isLoading && (
                <span className="ml-2 inline-flex items-center gap-1 text-[11px] text-ink-3">
                  <RefreshCw className="size-3 animate-spin" aria-hidden="true" />
                  {t('common.loading')}
                </span>
              )}
            </div>
          </div>
          <div className="flex shrink-0 flex-wrap items-center justify-end gap-2 pr-5">
            {stateVisual && (
              <span className={`inline-flex h-6 items-center gap-1.5 rounded-[6px] border border-transparent px-2 text-[11px] font-semibold ${stateVisual.tagClass}`}>
                <span className={`size-[5px] flex-none rounded-full ${stateVisual.pipClass}`} aria-hidden="true" />
                {t(stateVisual.labelKey)}
              </span>
            )}
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={!stats || isLoading || (range === 'all' && !stats)}
              onClick={handleViewLogs}
            >
              <Activity aria-hidden="true" />
              {t('usageDetail.viewLogs')}
            </Button>
          </div>
        </div>

        {/* Tab + 范围 */}
        <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b-[0.5px] border-hairline px-[22px] py-2.5">
          <Segmented<UsageTab>
            value={tab}
            onChange={setTab}
            groupLabel={t('usageDetail.tabOverview')}
            options={[
              { key: 'overview', label: t('usageDetail.tabOverview') },
              { key: 'detail', label: t('usageDetail.tabDetail') },
              { key: 'quality', label: t('usageDetail.tabQuality') },
            ]}
          />
          <div className="flex items-center gap-2">
            <span className="text-[10.5px] font-semibold uppercase tracking-[.07em] text-ink-3">
              {t('usageDetail.rangeLabel')}
            </span>
            <Segmented<UsageRangeKey>
              value={range}
              onChange={handleRangeChange}
              groupLabel={t('usageDetail.rangeLabel')}
              options={USAGE_RANGE_OPTIONS.map((option) => ({
                key: option.key,
                label: t(option.labelKey),
              }))}
            />
          </div>
        </div>

        {/* 内容区 */}
        <div className="min-h-0 flex-1 overflow-y-auto px-[22px] py-[18px] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
          {isLoading && !stats ? (
            <div className="flex items-center justify-center py-14 text-ink-3">
              <Loader2 className="size-6 animate-spin" aria-hidden="true" />
            </div>
          ) : isError && !stats ? (
            <div className="flex flex-col items-center gap-3 py-12 text-center">
              <div className="text-[12.5px] text-danger">{extractErrorMessage(error)}</div>
              <Button variant="outline" size="sm" onClick={() => void refetch()}>
                <RefreshCw aria-hidden="true" />
                {t('common.retry')}
              </Button>
            </div>
          ) : !stats ? (
            <div className="py-12 text-center text-[12.5px] text-ink-3">{t('usageDetail.noData')}</div>
          ) : tab === 'overview' ? (
            <OverviewTab
              stats={stats}
              range={range}
              trendPoints={trendPoints}
              topModel={topModel}
              fmtInt={fmtInt}
              fmtCost={fmtCost}
              fmtCostExact={fmtCostExact}
              t={t}
            />
          ) : tab === 'detail' ? (
            <DetailTab
              stats={stats}
              modelMetric={modelMetric}
              keyMetric={keyMetric}
              onModelMetricChange={setModelMetric}
              onKeyMetricChange={setKeyMetric}
              fmtInt={fmtInt}
              fmtCost={fmtCost}
              fmtCostExact={fmtCostExact}
              t={t}
            />
          ) : (
            <QualityTab stats={stats} fmtInt={fmtInt} t={t} />
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}

/** CST 今日 / 指定天数前的 CST 日期（与 daily-shared.cstDateString 同口径） */
const CST_OFFSET_MS = 8 * 3_600_000
const DAY_MS = 86_400_000
function cstDaysAgo(daysAgo: number): string {
  const cstMidnightMs = Math.floor((Date.now() + CST_OFFSET_MS) / DAY_MS) * DAY_MS
  return new Date(cstMidnightMs - daysAgo * DAY_MS).toISOString().slice(0, 10)
}
function cstToday(): string {
  return cstDaysAgo(0)
}

interface TabProps {
  stats: CredentialUsageStats
  fmtInt: (n: number) => string
  fmtCost: (n: number) => string
  fmtCostExact: (n: number) => string
  t: (key: string, options?: Record<string, unknown>) => string
}

function OverviewTab({
  stats,
  range,
  trendPoints,
  topModel,
  fmtInt,
  fmtCost,
  fmtCostExact,
  t,
}: {
  stats: CredentialUsageStats
  range: UsageRangeKey
  trendPoints: Array<{ date: string; credits: number }>
  topModel: ReturnType<typeof pickTopModel>
} & TabProps) {
  const totalTokens = stats.totalInputTokens + stats.totalOutputTokens
  const totalCostLabel =
    range === 'all'
      ? t('usageDetail.totalCostAll')
      : t('usageDetail.totalCostDays', { days: stats.periodDays || usageRangeToDays(range) })
  const showEmpty = shouldShowTrendEmpty(trendPoints, stats.totalRequests)
  const activeDaysText =
    range === 'all'
      ? t('usageDetail.activeDaysAll', { active: stats.activeDays })
      : t('usageDetail.activeDaysOf', {
          active: stats.activeDays,
          days: stats.periodDays || usageRangeToDays(range),
        })
  const avgResponseSamples = stats.quality.durationSamples
  return (
    <div className="space-y-4">
      <div className="grid gap-4 lg:grid-cols-[minmax(0,1.25fr)_minmax(260px,0.75fr)]">
        {/* 左侧：总费用 + 三指标 + 趋势 */}
        <section className="rounded-xl border border-transparent bg-surface-2 p-4">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0">
              <div className="text-[11.5px] font-medium text-ink-3">{totalCostLabel}</div>
              <div className="mt-1.5 font-mono text-[36px] font-semibold leading-none tracking-[-.02em] tabular-nums text-ink" title={fmtCostExact(stats.totalCost)}>
                {fmtCost(stats.totalCost)}
              </div>
            </div>
            <div className="flex gap-2">
              <div className="rounded-lg border border-transparent bg-surface px-2.5 py-1.5">
                <div className="text-[10.5px] text-ink-3">{t('usageDetail.totalTokens')}</div>
                <div className="font-mono text-[12px] font-semibold tabular-nums text-ink">{formatCompactToken(totalTokens)}</div>
              </div>
              <div className="rounded-lg border border-transparent bg-surface px-2.5 py-1.5">
                <div className="text-[10.5px] text-ink-3">{t('usageDetail.requests')}</div>
                <div className="font-mono text-[12px] font-semibold tabular-nums text-ink">{fmtInt(stats.totalRequests)}</div>
              </div>
            </div>
          </div>

          <div className="mt-4 grid gap-2.5 sm:grid-cols-3">
            <CompactMetric
              icon={<Zap />}
              label={t('usageDetail.totalRequests')}
              value={fmtInt(stats.totalRequests)}
            />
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
              value={formatAvgDuration(stats.quality.avgDurationMs, avgResponseSamples)}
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

        {/* 右侧：今日概览 + 日均基线 */}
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
              <SignalRow label={t('usageDetail.todayCost')} value={fmtCost(stats.today.cost)} />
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
              <SignalRow label={t('usageDetail.avgDailyCost')} value={fmtCost(stats.avgDailyCost)} />
              <SignalRow label={t('usageDetail.avgDailyRequests')} value={fmtInt(stats.avgDailyRequests)} />
              <SignalRow label={t('usageDetail.activeDays')} value={activeDaysText} />
            </div>
          </div>
        </section>
      </div>

      {/* 三摘要卡 */}
      <div className="grid gap-3 md:grid-cols-3">
        <HighlightStrip
          label={t('usageDetail.highestCostDay')}
          value={stats.highestCostDay ? stats.highestCostDay.date.slice(5) : '-'}
          detail={
            stats.highestCostDay
              ? `${fmtCostExact(stats.highestCostDay.cost)} · ${fmtInt(stats.highestCostDay.requests)} ${t('usageDetail.reqUnit')}`
              : '-'
          }
        />
        <HighlightStrip
          label={t('usageDetail.highestRequestDay')}
          value={stats.highestRequestDay ? stats.highestRequestDay.date.slice(5) : '-'}
          detail={
            stats.highestRequestDay
              ? `${fmtInt(stats.highestRequestDay.requests)} ${t('usageDetail.reqUnit')} · ${fmtCostExact(stats.highestRequestDay.cost)}`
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
    </div>
  )
}

function DetailTab({
  stats,
  modelMetric,
  keyMetric,
  onModelMetricChange,
  onKeyMetricChange,
  fmtInt,
  fmtCost,
  fmtCostExact,
  t,
}: {
  stats: CredentialUsageStats
  modelMetric: UsageMetricKey
  keyMetric: UsageMetricKey
  onModelMetricChange: (m: UsageMetricKey) => void
  onKeyMetricChange: (m: UsageMetricKey) => void
} & TabProps) {
  const sortedModels = useMemo(() => sortUsageModels(stats.models, modelMetric), [stats.models, modelMetric])
  const modelTotal = useMemo(
    () => sortedModels.reduce((sum, item) => sum + usageMetricValue(item, modelMetric), 0),
    [sortedModels, modelMetric],
  )
  const sortedKeys = useMemo(() => sortUsageKeys(stats.byApiKey, keyMetric), [stats.byApiKey, keyMetric])
  const keyTotal = useMemo(
    () => sortedKeys.reduce((sum, item) => sum + usageMetricValue(item, keyMetric), 0),
    [sortedKeys, keyMetric],
  )
  const topKey = sortedKeys[0]
  const totalTokens = stats.totalInputTokens + stats.totalOutputTokens
  const outputTokens = stats.totalOutputTokens
  const thinkingTokens = stats.quality.thinkingTokens
  const activeDaysText =
    stats.periodDays > 0 ? `${stats.activeDays} / ${stats.periodDays}` : `${stats.activeDays}`
  const metricValueText = (item: Parameters<typeof usageMetricValue>[0], metric: UsageMetricKey) => {
    const v = usageMetricValue(item, metric)
    return metric === 'tokens' ? formatCompactToken(v) : metric === 'cost' ? fmtCost(v) : fmtInt(v)
  }
  const metricDetailText = (
    item: { requests: number; inputTokens: number; outputTokens: number; cost: number; credits: number },
    metric: UsageMetricKey,
  ) => {
    const req = `${fmtInt(item.requests)} ${t('usageDetail.reqUnit')}`
    const tok = `${formatCompactToken(item.inputTokens + item.outputTokens)} ${t('usageDetail.tokUnit')}`
    const cost = fmtCostExact(item.cost)
    if (metric === 'tokens') return `${req} · ${cost}`
    if (metric === 'cost') return `${req} · ${tok}`
    return `${tok} · ${cost}`
  }

  return (
    <div className="space-y-4">
      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_300px]">
        {/* 模型分布 */}
        <section className="rounded-xl border border-transparent bg-surface-2 p-4">
          <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
            <div className="flex min-w-0 items-center gap-1.5 text-[11px] text-ink-3">
              <span className="truncate">
                {sortedModels[0]
                  ? t('usageDetail.topModelByMetric', { model: sortedModels[0].model })
                  : '-'}
              </span>
            </div>
            <div className="flex items-center gap-2">
              <span className="rounded-full bg-surface-3 px-2.5 py-0.5 font-mono text-[11px] font-semibold tabular-nums text-ink-2">
                {modelMetric === 'tokens'
                  ? formatCompactToken(modelTotal)
                  : modelMetric === 'cost'
                    ? fmtCost(modelTotal)
                    : fmtInt(modelTotal)}{' '}
                {t(METRIC_LABEL_KEY[modelMetric])}
              </span>
              <Segmented<UsageMetricKey>
                value={modelMetric}
                onChange={onModelMetricChange}
                groupLabel={t('usageDetail.modelDistribution')}
                options={USAGE_METRIC_OPTIONS.map((o) => ({ key: o.key, label: t(o.labelKey) }))}
              />
            </div>
          </div>
          {sortedModels.length === 0 ? (
            <div className="py-8 text-center text-[12px] text-ink-3">{t('usageDetail.noData')}</div>
          ) : (
            <div className="space-y-2">
              {sortedModels.map((m) => {
                const percent = modelTotal > 0 ? (usageMetricValue(m, modelMetric) / modelTotal) * 100 : 0
                return (
                  <DistributionRow
                    key={m.model}
                    label={m.model}
                    valueText={metricValueText(m, modelMetric)}
                    detailText={metricDetailText(m, modelMetric)}
                    percent={percent}
                  />
                )
              })}
            </div>
          )}
        </section>

        {/* Token 构成 */}
        <section className="rounded-xl border border-transparent bg-surface-2 p-4">
          <div className="mb-4 flex items-center gap-2">
            <span className="grid size-7 place-items-center rounded-[7px] bg-surface-3 text-ink-3">
              <Cpu className="size-[14px]" aria-hidden="true" />
            </span>
            <h4 className="text-[12.5px] font-semibold text-ink">{t('usageDetail.tokenBreakdown')}</h4>
          </div>
          <div className="space-y-3.5">
            <TokenBar label={t('usageDetail.inputTokens')} value={stats.totalInputTokens} total={totalTokens} />
            <TokenBar label={t('usageDetail.outputTokens')} value={outputTokens} total={totalTokens} />
            <TokenBar label={t('usageDetail.cacheReadTokens')} value={stats.totalCacheReadTokens} total={totalTokens} />
            <TokenBar label={t('usageDetail.thinkingTokens')} value={thinkingTokens} total={totalTokens} />
          </div>
        </section>
      </div>

      {/* 按 Key 分解 */}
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
              {keyMetric === 'tokens'
                ? formatCompactToken(keyTotal)
                : keyMetric === 'cost'
                  ? fmtCost(keyTotal)
                  : fmtInt(keyTotal)}{' '}
              {t(METRIC_LABEL_KEY[keyMetric])}
            </span>
            {sortedKeys.length > 0 && (
              <span className="rounded-full bg-surface-3 px-2.5 py-0.5 text-[11px] text-ink-2">
                {t('usageDetail.keyCount', { count: sortedKeys.length })}
              </span>
            )}
            <Segmented<UsageMetricKey>
              value={keyMetric}
              onChange={onKeyMetricChange}
              groupLabel={t('usageDetail.keyDistribution')}
              options={USAGE_METRIC_OPTIONS.map((o) => ({ key: o.key, label: t(o.labelKey) }))}
            />
          </div>
        </div>
        {sortedKeys.length === 0 ? (
          <div className="py-6 text-center text-[12px] text-ink-3">{t('usageDetail.keyEmpty')}</div>
        ) : (
          <div className="grid gap-2 sm:grid-cols-2">
            {sortedKeys.map((k) => {
              const percent = keyTotal > 0 ? (usageMetricValue(k, keyMetric) / keyTotal) * 100 : 0
              return (
                <DistributionRow
                  key={k.apiKeyId}
                  label={keyDisplayName(k, t)}
                  badge={k.apiKeyMasked}
                  valueText={metricValueText(k, keyMetric)}
                  detailText={metricDetailText(k, keyMetric)}
                  percent={percent}
                />
              )
            })}
          </div>
        )}
      </section>

      {/* 底部 KPI 四卡 */}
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
    </div>
  )
}

function QualityTab({ stats, fmtInt, t }: { stats: CredentialUsageStats; fmtInt: (n: number) => string } & Pick<TabProps, 't'>) {
  const q = stats.quality
  const attempts = q.completedRequests + q.failedRequests + q.clientAbortedRequests
  const errorTone = errorRateTone(q.errorRate, attempts)
  const firstTone = latencyTone(q.avgFirstTokenMs, q.firstTokenSamples, 2000, 5000)
  const p95Tone = latencyTone(q.p95DurationMs, q.durationSamples, 10000, 30000)
  const errorValue = qualityValueOrDash(formatRatePercent(q.errorRate), attempts)
  const errorDetail = `${fmtInt(q.failedRequests)} / ${fmtInt(attempts)} ${t('usageDetail.reqUnit')}`
  return (
    <div className="space-y-3">
      <div>
        <h4 className="text-[12.5px] font-semibold text-ink">{t('usageDetail.qualityTitle')}</h4>
        <p className="mt-0.5 text-[11.5px] text-ink-3">{t('usageDetail.qualityScopeHint')}</p>
      </div>
      <div className="grid gap-2.5 sm:grid-cols-2 lg:grid-cols-3">
        <QualityCard
          icon={<Activity />}
          label={t('usageDetail.errorRate')}
          value={errorValue}
          detail={errorDetail}
          tone={errorTone}
        />
        <QualityCard
          icon={<Clock3 />}
          label={t('usageDetail.avgFirstToken')}
          value={qualityValueOrDash(formatAvgDuration(q.avgFirstTokenMs, q.firstTokenSamples), q.firstTokenSamples)}
          detail={t('usageDetail.samplesCount', { count: fmtInt(q.firstTokenSamples) })}
          tone={firstTone}
        />
        <QualityCard
          icon={<Gauge />}
          label={t('usageDetail.p95Response')}
          value={qualityValueOrDash(formatAvgDuration(q.p95DurationMs, q.durationSamples), q.durationSamples)}
          detail={t('usageDetail.samplesCount', { count: fmtInt(q.durationSamples) })}
          tone={p95Tone}
        />
        <QualityCard
          icon={<Clock3 />}
          label={t('usageDetail.avgResponse')}
          value={qualityValueOrDash(formatAvgDuration(q.avgDurationMs, q.durationSamples), q.durationSamples)}
          detail={t('usageDetail.samplesCount', { count: fmtInt(q.durationSamples) })}
          tone="neutral"
        />
        <QualityCard
          icon={<Zap />}
          label={t('usageDetail.streamShare')}
          value={qualityValueOrDash(formatRatePercent(q.streamRate), q.completedRequests)}
          detail={t('usageDetail.ofRequests', {
            count: fmtInt(q.streamRequests),
            total: fmtInt(q.completedRequests),
          })}
          tone="neutral"
        />
        <QualityCard
          icon={<Cpu />}
          label={t('usageDetail.thinkingShare')}
          value={qualityValueOrDash(thinkingShare(q, stats.totalOutputTokens), q.completedRequests)}
          detail={
            stats.totalOutputTokens > 0
              ? t('usageDetail.thinkingTokensValue', { value: formatCompactToken(q.thinkingTokens) })
              : t('usageDetail.samplesCount', { count: fmtInt(q.completedRequests) })
          }
          tone="neutral"
        />
      </div>
    </div>
  )
}
