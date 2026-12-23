// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { toast } from '@/lib/toast'
import { RotateCw } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { DownloadCsvButton } from '@/components/download-csv-button'
import {
  UsageFilterSelects,
  UsageMetricsBar,
  useAccountFilterOptions,
} from '@/components/daily-shared'
import { ModelAggPanel } from '@/components/model-agg-panel'
import { PageHead } from '@/components/page-head'
import { PANEL, PANEL_FOOT, PANEL_TITLE, Pager, TableScroll } from '@/components/table-kit'
import {
  UsageLogTable,
  type AccountFilter,
  type ModelFilter,
} from '@/components/usage-log-table'
import { useDailyUsage, useDailyUsageRecords, useUsageModels } from '@/hooks/use-credentials'
import { useIpGeo } from '@/hooks/use-ip-geo'
import { downloadUsageRecordsCsv } from '@/api/credentials'
import { extractErrorMessage } from '@/lib/utils'
import { localeTag } from '@/lib/locale'
import type { UsageLogFilter, UsageSource } from '@/types/api'

interface DailyDetailPageProps {
  date: string
  onBack: () => void
  source: UsageSource | null
}

const PAGE_SIZE = 100

/** 按 UTC 解析 + 按 UTC 格式化，避免浏览器本地时区把 CST 日历日挪一天 */
function formatDateLabel(date: string): string {
  return new Date(`${date}T00:00:00Z`).toLocaleDateString(localeTag(), {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    timeZone: 'UTC',
  })
}

export function DailyDetailPage({ date, onBack, source }: DailyDetailPageProps) {
  const { t } = useTranslation()
  const [page, setPage] = useState(1)
  const [apiKeyId, setApiKeyId] = useState<number | null>(null)
  const [credentialId, setCredentialId] = useState<number | null>(null)
  const [sourceFilter, setSourceFilter] = useState<UsageSource | null>(source)
  const [model, setModel] = useState<string | null>(null)
  const accountOptions = useAccountFilterOptions()
  const filter: UsageLogFilter = { apiKeyId, credentialId, source: sourceFilter, model }
  const { data: recordsData, isLoading, refetch } = useDailyUsageRecords(
    date,
    page,
    PAGE_SIZE,
    filter,
  )
  const dailyUsage = useDailyUsage(filter)
  const {
    data: usageModels,
    isError: modelsError,
    refetch: refetchModels,
  } = useUsageModels(date, date, filter)
  const queryClient = useQueryClient()
  const [refreshing, setRefreshing] = useState(false)

  const handleApiKeyChange = (id: number | null) => {
    setApiKeyId(id)
    setPage(1)
  }

  const handleCredentialChange = (id: number | null) => {
    setCredentialId(id)
    setPage(1)
    // 账号与来源属于同一维度：切换账号时清掉不匹配的来源
    if (id == null) return
    const nextSource: UsageSource = id < 0 ? 'codex' : 'kiro'
    if (sourceFilter !== null && sourceFilter !== nextSource) setSourceFilter(null)
  }

  const handleSourceChange = (next: UsageSource | null) => {
    setSourceFilter(next)
    setPage(1)
  }

  const handleModelChange = (next: string | null) => {
    setModel(next)
    setPage(1)
  }

  const accountFilter: AccountFilter = {
    value: credentialId,
    options: accountOptions,
    onChange: handleCredentialChange,
  }
  const modelFilter: ModelFilter = {
    value: model,
    options: usageModels ?? [],
    onChange: handleModelChange,
  }

  const records = recordsData?.records ?? []
  const totalRecords = recordsData?.total ?? 0
  const totalPages = Math.max(1, recordsData?.totalPages ?? 1)

  const pageIps = records.map((r) => r.clientIp).filter((ip): ip is string => !!ip)
  const geoMap = useIpGeo(pageIps)

  const label = formatDateLabel(date)

  // refetch 默认不抛异常，失败只体现在返回结果上，须显式检查（与其余页刷新同口径）
  const handleRefresh = async () => {
    setRefreshing(true)
    try {
      const [, ...results] = await Promise.all([
        queryClient.invalidateQueries({ queryKey: ['usageByModel'] }),
        refetch(),
        dailyUsage.refetch(),
        refetchModels(),
      ])
      const failed = results.find((result) => result.isError)
      if (failed) {
        toast.error(extractErrorMessage(failed.error))
        return
      }
      toast.success(t('dailyStats.toastDetailRefreshed'))
    } catch (error) {
      toast.error(extractErrorMessage(error))
    } finally {
      setRefreshing(false)
    }
  }

  return (
    <div className="flex h-[calc(100vh-56px)] min-h-[480px] flex-col">
      <PageHead
        crumb={[t('dashboard.navMain'), t('dailyStats.pageTitle'), label]}
        title={t('dailyStats.detailTitle', { date: label })}
        note={t('dailyStats.detailNote', { size: PAGE_SIZE })}
        onBack={onBack}
        actions={
          <>
            <UsageFilterSelects
              apiKeyId={apiKeyId}
              onApiKeyChange={handleApiKeyChange}
              credentialId={credentialId}
              onCredentialChange={handleCredentialChange}
              source={sourceFilter}
              onSourceChange={handleSourceChange}
            />
            <DownloadCsvButton
              onDownload={() => downloadUsageRecordsCsv(date, date, filter)}
            />
            <Button variant="outline" onClick={handleRefresh} disabled={isLoading || refreshing}>
              <RotateCw className={isLoading || refreshing ? 'animate-spin' : ''} aria-hidden="true" />
              {t('common.refresh')}
            </Button>
          </>
        }
      />

      {modelsError && (
        <p role="alert" className="pb-2 text-[11.5px] text-danger">
          {t('dailyStats.modelOptionsFailed')}
        </p>
      )}

      <UsageMetricsBar
        daily={dailyUsage.data}
        from={date}
        to={date}
        isDailyLoading={dailyUsage.isLoading}
        isDailyError={dailyUsage.isError}
        totalRecords={totalRecords}
        page={page}
        totalPages={totalPages}
      />

      {/* 按模型分组（全量）：与详情页同款可折叠面板 */}
      <ModelAggPanel from={date} to={date} filter={filter} />

      {/* 请求日志（.panel + .tscroll + .panel-foot），与 API Key 详情页共用同一张表 */}
      <div className="mt-[15px] flex min-h-0 flex-1 flex-col">
        <h3 className={PANEL_TITLE}>{t('common.requestLog')}</h3>
        <section className={`${PANEL} flex min-h-0 flex-1 flex-col`}>
          <TableScroll className="relative min-h-0 flex-1 overflow-y-auto">
            <UsageLogTable
              records={records}
              geoMap={geoMap}
              isLoading={isLoading}
              accountFilter={accountFilter}
              modelFilter={modelFilter}
            />
          </TableScroll>

          <div className={PANEL_FOOT}>
            <div className="ml-auto flex flex-none items-center gap-2">
              <span>{t('apiKeys.footRecords', { count: totalRecords })}</span>
              {totalRecords > 0 && (
                <>
                  <Pager page={page} totalPages={totalPages} onPage={setPage} />
                  <span>{t('credentials.footPerPage', { size: PAGE_SIZE })}</span>
                </>
              )}
            </div>
          </div>
        </section>
      </div>
    </div>
  )
}
