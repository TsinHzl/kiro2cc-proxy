// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { toast } from '@/lib/toast'
import { BarChart3, CalendarDays, RotateCw } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { DownloadCsvButton } from '@/components/download-csv-button'
import {
  CustomRangeDialog,
  RANGE_DAYS,
  UsageFilterSelects,
  UsageMetricsBar,
  cstDateString,
  useAccountFilterOptions,
  type CustomRange,
} from '@/components/daily-shared'
import { ModelAggPanel } from '@/components/model-agg-panel'
import { PageHead } from '@/components/page-head'
import { PANEL, PANEL_FOOT, PANEL_TITLE, Pager, TableScroll } from '@/components/table-kit'
import { Segmented, Toolbar } from '@/components/toolbar'
import { UsageLogTable, type AccountFilter, type ModelFilter, type TextFilter } from '@/components/usage-log-table'
import { useDailyUsage, useDailyUsageRecords, useUsageIps, useUsageModels, useUsageRecordsByRange } from '@/hooks/use-credentials'
import { useIpGeo } from '@/hooks/use-ip-geo'
import { downloadUsageRecordsCsv } from '@/api/credentials'
import { extractErrorMessage } from '@/lib/utils'
import type { DailySummary, UsageLogFilter, UsageSource } from '@/types/api'

interface DailyStatsPageProps {
  onBack: () => void
  onOpenSummary: () => void
  showBack?: boolean
  range: RangeKey
  onRangeChange: (r: RangeKey) => void
  customRange: CustomRange | null
  onCustomRangeChange: (r: CustomRange | null) => void
  apiKeyId: number | null
  onApiKeyChange: (id: number | null) => void
  credentialId: number | null
  onCredentialChange: (id: number | null) => void
  source: UsageSource | null
  onSourceChange: (source: UsageSource | null) => void
  model: string | null
  onModelChange: (model: string | null) => void
  ip: string | null
  onIpChange: (ip: string | null) => void
}

export type RangeKey = 'today' | 'yesterday' | '7' | '30' | 'custom'

/** 刷新按钮管辖的查询键前缀（失效与失败判定共用一份定义） */
const REFRESH_QUERY_ROOTS = [
  'dailyUsage',
  'dailyUsageRecords',
  'usageRecordsByRange',
  'usageByModel',
  'usageModels',
  'usageIps',
] as const

export function DailyStatsPage({
  onBack,
  onOpenSummary,
  showBack = true,
  range,
  onRangeChange,
  customRange,
  onCustomRangeChange,
  apiKeyId,
  onApiKeyChange,
  credentialId,
  onCredentialChange,
  source,
  onSourceChange,
  model,
  onModelChange,
  ip,
  onIpChange,
}: DailyStatsPageProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const filter: UsageLogFilter = { apiKeyId, credentialId, source, model, ip }
  // 保持无条件挂载：60s 轮询触发重渲染驱动今日视图跨午夜滚动日期（不依赖区间模式被选中）
  const { data: dailyUsage, isLoading, isError } = useDailyUsage(filter)
  const [dialogOpen, setDialogOpen] = useState(false)
  const [refreshing, setRefreshing] = useState(false)

  const isFixedRange = range === '7' || range === '30'
  const now = Date.now()
  const todayCst = cstDateString(0, now)
  // 7/30 tab 的明细区间：最近 N 天 CST 闭区间（含今天），与自定义区间选最近 N 天同口径
  const fixedRangeObj = isFixedRange
    ? { from: cstDateString(RANGE_DAYS[range] - 1, now), to: todayCst }
    : null
  const singleDayCst = range === 'yesterday' ? cstDateString(1, now) : todayCst
  // 当前展示的明细区间（今日 / 昨日 / 最近 N 天 / 已应用的自定义区间）：CSV 导出、按钮文案与自定义弹窗回填共用
  const displayRange: CustomRange =
    range === 'custom' && customRange
      ? customRange
      : (fixedRangeObj ?? { from: singleDayCst, to: singleDayCst })
  const { data: usageModels, isError: modelsError } =
    useUsageModels(displayRange.from, displayRange.to, filter)
  const { data: usageIps, isError: ipsError } = useUsageIps(displayRange.from, displayRange.to, filter)
  const ipFilter = { value: ip, options: usageIps ?? [], onChange: onIpChange }
  const accountOptions = useAccountFilterOptions()
  // 账号与来源属于同一维度：切换账号时清掉不匹配的来源
  const handleAccountChange = (id: number | null) => {
    onCredentialChange(id)
    if (id == null) return
    const nextSource: UsageSource = id < 0 ? 'codex' : 'kiro'
    if (source !== null && source !== nextSource) onSourceChange(null)
  }
  const accountFilter: AccountFilter = {
    value: credentialId,
    options: accountOptions,
    onChange: handleAccountChange,
  }
  const modelFilter: ModelFilter = {
    value: model,
    options: usageModels ?? [],
    onChange: onModelChange,
  }

  // 使全部用量查询失效并等待重拉：当前 tab 的明细（dailyUsageRecords /
  // usageRecordsByRange）与汇总数据（dailyUsage）一并刷新，避免刷新按钮与可见内容脱钩。
  // invalidateQueries 的 promise 不反映查询失败（错误入 query state、promise 不 reject），
  // 须在失效完成后读缓存状态判定。不传 refetchType 时只重拉活跃查询：非活跃缓存页
  // 已被标记 stale，切回该 tab 时自动重拉，无需此刻连带给不可见分页加压。
  const handleRefresh = async () => {
    try {
      await Promise.all(
        REFRESH_QUERY_ROOTS.map((root) => queryClient.invalidateQueries({ queryKey: [root] })),
      )
    } catch (err) {
      // throwOnError 场景下 invalidate 会 reject，此时缓存状态判定不可达，直接报错兜底
      toast.error(extractErrorMessage(err))
      return
    }
    // 失败判定只看有 observer 的活跃查询，避免用户看不见的分页失败掩盖可见数据刷新成功
    const failed = queryClient
      .getQueryCache()
      .findAll({
        predicate: (q) =>
          q.observers.length > 0 && REFRESH_QUERY_ROOTS.some((root) => root === q.queryKey[0]),
      })
      .find((q) => q.state.status === 'error')
    if (failed) {
      toast.error(extractErrorMessage(failed.state.error))
      return
    }
    toast.success(t('dailyStats.toastRefreshed'))
  }

  const handleRefreshClick = async () => {
    setRefreshing(true)
    try {
      await handleRefresh()
    } finally {
      setRefreshing(false)
    }
  }

  // 筛选与时间范围控件：2xl+ 并入页头右侧保持单行；<2xl 下沉到独立 Toolbar 避免页头拥挤折行
  const filterControls = (
    <>
      <UsageFilterSelects
        apiKeyId={apiKeyId}
        onApiKeyChange={onApiKeyChange}
        credentialId={credentialId}
        onCredentialChange={onCredentialChange}
        source={source}
        onSourceChange={onSourceChange}
      />
      <Segmented
        value={range}
        onChange={onRangeChange}
        groupLabel={t('dailyStats.rangeGroupLabel')}
        options={[
          { key: 'today', label: t('dailyStats.rangeToday') },
          { key: 'yesterday', label: t('dailyStats.rangeYesterday') },
          { key: '7', label: t('dailyStats.rangeDaysShort', { days: 7 }) },
          { key: '30', label: t('dailyStats.rangeDaysShort', { days: 30 }) },
        ]}
      />
      {/* 日期范围按钮：点击弹出自定义日期对话框（应用成功才切到 custom 视图） */}
      <Button
        variant="outline"
        className="gap-[7px] px-2.5 font-mono text-[11.5px] tabular-nums"
        title={t('dailyStats.rangeSpanLabel')}
        onClick={() => setDialogOpen(true)}
      >
        <CalendarDays strokeWidth={1.7} aria-hidden="true" />
        {`${displayRange.from} — ${displayRange.to}`}
      </Button>
    </>
  )

  return (
    <div className="flex h-[calc(100vh-56px)] min-h-[480px] flex-col">
      <PageHead
        crumb={[t('dashboard.navMain'), t('dailyStats.pageTitle')]}
        title={t('dailyStats.pageTitle')}
        note={t('dailyStats.headNote')}
        onBack={showBack ? onBack : undefined}
        actions={
          <>
            <div className="hidden 2xl:flex 2xl:items-center 2xl:gap-2">{filterControls}</div>
            {/* 每日统计入口：进入独立汇总页（指标卡 + 趋势图 + 日期汇总表） */}
            <Button variant="outline" onClick={onOpenSummary}>
              <BarChart3 aria-hidden="true" />
              {t('dailyStats.navSummaryButton')}
            </Button>
            <DownloadCsvButton
              onDownload={() => downloadUsageRecordsCsv(displayRange.from, displayRange.to, filter)}
            />
            <Button variant="outline" onClick={handleRefreshClick} disabled={isLoading || refreshing}>
              <RotateCw className={isLoading || refreshing ? 'animate-spin' : ''} aria-hidden="true" />
              {t('common.refresh')}
            </Button>
          </>
        }
      />

      <Toolbar className="-mt-1.5 pb-[14px] pt-0 2xl:hidden">{filterControls}</Toolbar>
      {ipsError && (
        <p role="alert" className="pb-2 text-[11.5px] text-danger">
          {t('dailyStats.ipOptionsFailed')}
        </p>
      )}
      {modelsError && (
        <p role="alert" className="pb-2 text-[11.5px] text-danger">
          {t('dailyStats.modelOptionsFailed')}
        </p>
      )}

      {/* 三态均为明细记录表：单日（今日 / 昨日）/ 自定义区间 / 最近 N 天固定区间（与自定义区间呈现一致） */}
      {range === 'today' || range === 'yesterday' ? (
        <TodayRecordsView
          daily={dailyUsage}
          dailyLoading={isLoading}
          dailyError={isError}
          filter={filter}
          accountFilter={accountFilter}
          ipFilter={ipFilter}
          modelFilter={modelFilter}
          dateCst={displayRange.from}
        />
      ) : range === 'custom' && customRange ? (
        <CustomRangeRecordsView
          range={customRange}
          daily={dailyUsage}
          dailyLoading={isLoading}
          dailyError={isError}
          filter={filter}
          accountFilter={accountFilter}
          ipFilter={ipFilter}
          modelFilter={modelFilter}
        />
      ) : fixedRangeObj ? (
        <CustomRangeRecordsView
          range={fixedRangeObj}
          daily={dailyUsage}
          dailyLoading={isLoading}
          dailyError={isError}
          filter={filter}
          accountFilter={accountFilter}
          ipFilter={ipFilter}
          modelFilter={modelFilter}
        />
      ) : (
        <TodayRecordsView
          daily={dailyUsage}
          dailyLoading={isLoading}
          dailyError={isError}
          filter={filter}
          accountFilter={accountFilter}
          ipFilter={ipFilter}
          modelFilter={modelFilter}
          dateCst={displayRange.from}
        />
      )}

      <CustomRangeDialog
        open={dialogOpen}
        onOpenChange={setDialogOpen}
        onApply={(r) => {
          onCustomRangeChange(r)
          onRangeChange('custom')
          setDialogOpen(false)
        }}
        // 回填当前正在展示的区间（今日 / 最近 N 天 / 已应用的自定义），而非仅已应用的 custom
        initial={displayRange}
      />
    </div>
  )
}

/** 父页下发的日报查询状态与过滤条件（总计取自日报，与明细分页独立） */
interface DailyTotalsProps {
  daily: DailySummary[] | undefined
  dailyLoading: boolean
  dailyError: boolean
  filter: UsageLogFilter
  accountFilter: AccountFilter
  ipFilter: TextFilter
  modelFilter: ModelFilter
}

/** 单日明细视图的分页大小（与单日明细页一致） */
const TODAY_PAGE_SIZE = 100

/**
 * 「今日」/「昨日」tab：单日（CST）请求明细记录表。
 *
 * - 复用父组件的北京时间日期，确保明细、指标与导出区间一致。
 * - 与 DailyDetailPage 的差异：无独立 PageHead/面包屑（tab 内嵌在本页），
 *   复用其明细表体 UsageLogTable
 */
function TodayRecordsView({ daily, dailyLoading, dailyError, filter, accountFilter, ipFilter, modelFilter, dateCst }: DailyTotalsProps & { dateCst: string }) {
  const { t } = useTranslation()
  const [page, setPage] = useState(1)
  const { data: recordsData, isLoading, isError } = useDailyUsageRecords(
    dateCst,
    page,
    TODAY_PAGE_SIZE,
    filter,
  )

  // 跨 CST 午夜日期滚动或切换过滤条件后重置回第一页，避免停留在已越界的旧页码
  const queryKey = JSON.stringify([dateCst, filter])
  const [lastQueryKey, setLastQueryKey] = useState(queryKey)
  if (lastQueryKey !== queryKey) {
    setLastQueryKey(queryKey)
    setPage(1)
  }

  const records = recordsData?.records ?? []
  const totalRecords = recordsData?.total ?? 0
  const totalPages = Math.max(1, recordsData?.totalPages ?? 1)

  const pageIps = records.map((r) => r.clientIp).filter((ip): ip is string => !!ip)
  const geoMap = useIpGeo(pageIps)

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <UsageMetricsBar
        ip={filter.ip}
        daily={daily}
        from={dateCst}
        to={dateCst}
        isDailyLoading={dailyLoading}
        isDailyError={dailyError}
        totalRecords={totalRecords}
        page={page}
        totalPages={totalPages}
      />

      {/* 按模型分组（全量）：与详情页同款可折叠面板 */}
      <ModelAggPanel from={dateCst} to={dateCst} filter={filter} />

      {/* 请求日志（.panel + .tscroll + .panel-foot），与单日明细页共用同一张表 */}
      <div className="mt-[15px] flex min-h-0 flex-1 flex-col">
        <h3 className={PANEL_TITLE}>{t('common.requestLog')}</h3>
        <section className={`${PANEL} flex min-h-0 flex-1 flex-col`}>
          <TableScroll className="relative min-h-0 flex-1 overflow-y-auto">
            <UsageLogTable
              records={records}
              geoMap={geoMap}
              isLoading={isLoading}
              isError={isError}
              accountFilter={accountFilter}
              ipFilter={ipFilter}
              modelFilter={modelFilter}
            />
          </TableScroll>

          <div className={PANEL_FOOT}>
            <div className="ml-auto flex flex-none items-center gap-2">
              <span>{t('apiKeys.footRecords', { count: totalRecords })}</span>
              {totalRecords > 0 && (
                <>
                  <Pager page={page} totalPages={totalPages} onPage={setPage} />
                  <span>{t('credentials.footPerPage', { size: TODAY_PAGE_SIZE })}</span>
                </>
              )}
            </div>
          </div>
        </section>
      </div>
    </div>
  )
}

/** 区间明细的截断上限（与后端 MAX_RANGE_TOTAL 对齐），用于截断提示判定 */
const RANGE_MAX_TOTAL = 10_000

/** 自定义区间视图的每页大小（与今日视图一致） */
const RANGE_PAGE_SIZE = 100

/** 「自定义」tab 主体：已应用区间的请求明细记录表（结构与今日视图同构） */
function CustomRangeRecordsView({
  range,
  daily,
  dailyLoading,
  dailyError,
  filter,
  accountFilter,
  ipFilter,
  modelFilter,
}: { range: CustomRange } & DailyTotalsProps) {
  const { t } = useTranslation()
  const [page, setPage] = useState(1)

  // 重新应用新区间或切换过滤条件后重置回第一页，避免残留页码越界（与今日视图跨午夜重置同模式）
  const rangeKey = JSON.stringify([range.from, range.to, filter])
  const [lastRangeKey, setLastRangeKey] = useState(rangeKey)
  if (lastRangeKey !== rangeKey) {
    setLastRangeKey(rangeKey)
    setPage(1)
  }

  const { data: recordsData, isLoading, isError } = useUsageRecordsByRange(
    range.from,
    range.to,
    page,
    RANGE_PAGE_SIZE,
    filter,
  )

  const records = recordsData?.records ?? []
  const totalRecords = recordsData?.total ?? 0
  const totalPages = Math.max(1, recordsData?.totalPages ?? 1)
  const truncated = totalRecords > RANGE_MAX_TOTAL

  const pageIps = records.map((r) => r.clientIp).filter((ip): ip is string => !!ip)
  const geoMap = useIpGeo(pageIps)

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <UsageMetricsBar
        ip={filter.ip}
        daily={daily}
        from={range.from}
        to={range.to}
        isDailyLoading={dailyLoading}
        isDailyError={dailyError}
        totalRecords={totalRecords}
        page={page}
        totalPages={totalPages}
      />

      {/* 按模型分组（全量）：与详情页同款可折叠面板 */}
      <ModelAggPanel from={range.from} to={range.to} filter={filter} />

      {/* 请求日志（.panel + .tscroll + .panel-foot），与今日视图共用同一张表 */}
      <div className="mt-[15px] flex min-h-0 flex-1 flex-col">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <h3 className={PANEL_TITLE}>{t('common.requestLog')}</h3>
          {/* 区间摘要 + 截断提示（匹配超上限时后端已降序截断到最新 10000 条） */}
          <div className="flex flex-wrap items-baseline gap-2 text-[11px] text-ink-3">
            <span className="font-mono tabular-nums">
              {range.from} — {range.to}
            </span>
            {truncated && <span className="text-warn">{t('dailyStats.customTruncated')}</span>}
          </div>
        </div>
        <section className={`${PANEL} flex min-h-0 flex-1 flex-col`}>
          <TableScroll className="relative min-h-0 flex-1 overflow-y-auto">
            <UsageLogTable
              records={records}
              geoMap={geoMap}
              isLoading={isLoading}
              isError={isError}
              accountFilter={accountFilter}
              ipFilter={ipFilter}
              modelFilter={modelFilter}
            />
          </TableScroll>

          <div className={PANEL_FOOT}>
            <div className="ml-auto flex flex-none items-center gap-2">
              <span>{t('apiKeys.footRecords', { count: totalRecords })}</span>
              {totalRecords > 0 && (
                <>
                  <Pager page={page} totalPages={totalPages} onPage={setPage} />
                  <span>{t('credentials.footPerPage', { size: RANGE_PAGE_SIZE })}</span>
                </>
              )}
            </div>
          </div>
        </section>
      </div>
    </div>
  )
}
