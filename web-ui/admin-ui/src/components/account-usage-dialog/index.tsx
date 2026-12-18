// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Activity, BarChart3, Loader2, RefreshCw } from 'lucide-react'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Segmented } from '@/components/toolbar'
import { cstDateString } from '@/components/daily-shared'
import { useCredentialUsageStats } from '@/hooks/use-credentials'
import { ACCOUNT_STATE_VISUAL, type AccountStateFor, type AccountStateVisual } from '@/lib/account-state'
import { extractErrorMessage } from '@/lib/utils'
import {
  USAGE_RANGE_OPTIONS,
  buildAllRangePoints,
  buildUsageDayWindow,
  jumpRangeForLogs,
  pickTopModel,
  rangeSummaryText,
  usageRangeToDays,
  type LogJumpRange,
  type UsageMetricKey,
  type UsageRangeKey,
} from '@/lib/account-usage'
import type { CredentialStatusItem, CredentialUsageStats } from '@/types/api'
import type { Translate } from './format'
import { OverviewTab } from './overview-tab'
import { DetailTab } from './detail-tab'
import { QualityTab } from './quality-tab'

interface AccountUsageDialogProps {
  credentialId: number | null
  credential: CredentialStatusItem | null
  stateFor: AccountStateFor
  open: boolean
  onOpenChange: (open: boolean) => void
  onViewLogs: (credentialId: number, range: LogJumpRange) => void
}

type UsageTab = 'overview' | 'detail' | 'quality'

/** 顶栏：账号标识 + 状态徽章 + 查看日志按钮 */
function UsageDialogHeader({
  displayName,
  stateVisual,
  range,
  stats,
  isLoading,
  isFetching,
  viewLogsDisabled,
  onViewLogs,
  t,
}: {
  displayName: string
  stateVisual: AccountStateVisual | null
  range: UsageRangeKey
  stats: CredentialUsageStats | undefined
  isLoading: boolean
  isFetching: boolean
  viewLogsDisabled: boolean
  onViewLogs: () => void
  t: Translate
}) {
  // 顶栏副标题：有数据 → 范围说明；首次加载中 → 加载中；失败且无数据 → 不显示加载文案
  const subtitle = stats
    ? rangeSummaryText(range, stats.periodDays, t)
    : isLoading
      ? t('common.loading')
      : null
  return (
    <div className="flex shrink-0 flex-wrap items-center gap-3 border-b-[0.5px] border-hairline px-[22px] py-4">
      <div className="grid size-10 shrink-0 place-items-center rounded-[10px] bg-surface-3 text-ink-2">
        <BarChart3 className="size-[18px]" strokeWidth={1.8} aria-hidden="true" />
      </div>
      <div className="min-w-0 flex-1">
        <DialogTitle className="truncate text-[15px] font-semibold tracking-tight text-ink">
          {t('usageDetail.title', { name: displayName })}
        </DialogTitle>
        <div className="mt-0.5 flex items-center gap-2 truncate text-[11.5px] text-ink-3">
          {subtitle && <span className="truncate">{subtitle}</span>}
          {isFetching && !isLoading && (
            <span className="inline-flex shrink-0 items-center gap-1 text-[11px] text-ink-3">
              <RefreshCw className="size-3 animate-spin" aria-hidden="true" />
              {t('common.loading')}
            </span>
          )}
        </div>
      </div>
      <div className="flex shrink-0 flex-wrap items-center justify-end gap-2 pr-5">
        {stateVisual && (
          <span
            className={`inline-flex h-6 items-center gap-1.5 rounded-[6px] border border-transparent px-2 text-[11px] font-semibold ${stateVisual.tagClass}`}
          >
            <span className={`size-[5px] flex-none rounded-full ${stateVisual.pipClass}`} aria-hidden="true" />
            {t(stateVisual.labelKey)}
          </span>
        )}
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={viewLogsDisabled}
          onClick={onViewLogs}
        >
          <Activity aria-hidden="true" />
          {t('usageDetail.viewLogs')}
        </Button>
      </div>
    </div>
  )
}

/** Tab + 范围栏 */
function UsageDialogToolbar({
  tab,
  onTabChange,
  range,
  onRangeChange,
  t,
}: {
  tab: UsageTab
  onTabChange: (tab: UsageTab) => void
  range: UsageRangeKey
  onRangeChange: (range: UsageRangeKey) => void
  t: Translate
}) {
  return (
    <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b-[0.5px] border-hairline px-[22px] py-2.5">
      <Segmented<UsageTab>
        value={tab}
        onChange={onTabChange}
        groupLabel={t('usageDetail.tabGroupLabel')}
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
          onChange={onRangeChange}
          groupLabel={t('usageDetail.rangeLabel')}
          options={USAGE_RANGE_OPTIONS.map((option) => ({
            key: option.key,
            label: t(option.labelKey),
          }))}
        />
      </div>
    </div>
  )
}

interface UsageDialogBodyProps {
  tab: UsageTab
  range: UsageRangeKey
  stats: CredentialUsageStats | undefined
  isLoading: boolean
  isError: boolean
  error: unknown
  onRetry: () => void
  modelMetric: UsageMetricKey
  keyMetric: UsageMetricKey
  onModelMetricChange: (m: UsageMetricKey) => void
  onKeyMetricChange: (m: UsageMetricKey) => void
  t: Translate
}

/** 内容区：加载 / 错误（含轮询失败）/ 空数据 / 三个 Tab（按 Tab 直接分派，避免嵌套三元） */
function UsageDialogBody(props: UsageDialogBodyProps) {
  const { tab, range, stats, isLoading, isError, error, onRetry, t } = props
  if (isLoading && !stats) {
    return (
      <div className="flex items-center justify-center py-14 text-ink-3">
        <Loader2 className="size-6 animate-spin" aria-hidden="true" />
      </div>
    )
  }
  if (isError) {
    return (
      <div className="flex flex-col items-center gap-3 py-12 text-center">
        <div className="text-[12.5px] text-danger">{extractErrorMessage(error)}</div>
        <Button variant="outline" size="sm" onClick={onRetry}>
          <RefreshCw aria-hidden="true" />
          {t('common.retry')}
        </Button>
      </div>
    )
  }
  if (!stats) {
    return <div className="py-12 text-center text-[12.5px] text-ink-3">{t('usageDetail.noData')}</div>
  }
  if (tab === 'overview') {
    const days = usageRangeToDays(range)
    const trendPoints =
      range === 'all'
        ? buildAllRangePoints(stats.history)
        : buildUsageDayWindow(stats.history, days, stats.fromDate)
    return (
      <OverviewTab
        stats={stats}
        range={range}
        trendPoints={trendPoints}
        topModel={pickTopModel(stats.models)}
        t={t}
      />
    )
  }
  if (tab === 'detail') {
    return (
      <DetailTab
        stats={stats}
        modelMetric={props.modelMetric}
        keyMetric={props.keyMetric}
        onModelMetricChange={props.onModelMetricChange}
        onKeyMetricChange={props.onKeyMetricChange}
        t={t}
      />
    )
  }
  return <QualityTab stats={stats} t={t} />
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

  // 与 handleViewLogs 守卫对齐：全部范围且无数据时不可跳（无 fromDate）；迭代中禁用
  const viewLogsDisabled = isLoading || (range === 'all' && !stats)

  const handleViewLogs = () => {
    if (credentialId === null || viewLogsDisabled) return
    const mapped = jumpRangeForLogs(range, stats ?? null, cstDateString(0), cstDateString)
    if (mapped) onViewLogs(credentialId, mapped)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="credential-dialog flex max-h-[90vh] flex-col overflow-hidden gap-0 rounded-2xl border-transparent bg-glass-pop p-0 sm:max-w-[960px] sm:p-0">
        <UsageDialogHeader
          displayName={displayName}
          stateVisual={stateVisual}
          range={range}
          stats={stats}
          isLoading={isLoading}
          isFetching={isFetching}
          viewLogsDisabled={viewLogsDisabled}
          onViewLogs={handleViewLogs}
          t={t}
        />
        <UsageDialogToolbar
          tab={tab}
          onTabChange={setTab}
          range={range}
          onRangeChange={setRange}
          t={t}
        />
        <div className="min-h-0 flex-1 overflow-y-auto px-[22px] py-[18px] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
          <UsageDialogBody
            tab={tab}
            range={range}
            stats={stats}
            isLoading={isLoading}
            isError={isError}
            error={error}
            onRetry={() => void refetch()}
            modelMetric={modelMetric}
            keyMetric={keyMetric}
            onModelMetricChange={setModelMetric}
            onKeyMetricChange={setKeyMetric}
            t={t}
          />
        </div>
      </DialogContent>
    </Dialog>
  )
}
