// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from '@/lib/toast'
import { Activity, Calendar, Coins, Cpu, DollarSign, RotateCw } from 'lucide-react'
import { useQueryClient } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { DownloadCsvButton } from '@/components/download-csv-button'
import { Metric, MetricFoot, MetricValue, MetricsBar } from '@/components/metrics'
import { ModelAggPanel } from '@/components/model-agg-panel'
import { PageHead } from '@/components/page-head'
import { PANEL, PANEL_FOOT, PANEL_TITLE, Pager, TableScroll } from '@/components/table-kit'
import { UsageLogTable, formatCost, type ModelFilter } from '@/components/usage-log-table'
import {
  useCredentials,
  useCredentialUsageRecords,
  useCredentialUsageSummary,
  useCredentialTodaySummary,
  useUsageModels,
} from '@/hooks/use-credentials'
import { useIpGeo } from '@/hooks/use-ip-geo'
import { ACCOUNT_STATE_VISUAL, accountLabel, type AccountStateFor } from '@/lib/account-state'
import { downloadCredentialUsageRecordsCsv } from '@/api/credentials'
import { extractErrorMessage } from '@/lib/utils'
import { formatCompactToken, formatTokenCount, localeTag } from '@/lib/locale'

interface CredentialDetailPageProps {
  stateFor: AccountStateFor
  credentialId: number
  onBack: () => void
}

const PAGE_SIZE = 100

/** Credits 展示：不小于 1 万时用紧凑缩写，避免 8 列窄格内长整数溢出 */
const creditsText = (n: number) => (n >= 1e4 ? formatCompactToken(n) : n.toFixed(4))

/** 状态标签（设计稿 .tag）：20px 高 + 5px pip，配色取自账号管理页同一套派生状态 */
const TAG =
  'inline-flex h-5 items-center gap-[5px] whitespace-nowrap rounded-[6px] border px-[7px] text-[11px] font-semibold'

export function CredentialDetailPage({ credentialId, stateFor, onBack }: CredentialDetailPageProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [page, setPage] = useState(1)
  const [model, setModel] = useState<string | null>(null)
  const [refreshing, setRefreshing] = useState(false)

  const { data: credentialsData } = useCredentials()
  const { data: recordsData, isLoading, refetch } = useCredentialUsageRecords(credentialId, page, PAGE_SIZE, model)
  // 两个汇总查询保留 query 对象以便刷新时一并 refetch
  const todayQuery = useCredentialTodaySummary(credentialId, true, model)
  const summaryQuery = useCredentialUsageSummary(credentialId, true, model)
  const {
    data: usageModels,
    isError: modelsError,
    refetch: refetchModels,
  } = useUsageModels(undefined, undefined, { credentialId })
  const modelFilter: ModelFilter = {
    value: model,
    options: usageModels ?? [],
    onChange: (next) => {
      setModel(next)
      setPage(1)
    },
  }
  const todaySummary = todayQuery.data
  const usageSummary = summaryQuery.data

  const credential = credentialsData?.credentials.find((c) => c.id === credentialId)
  const visual = credential ? ACCOUNT_STATE_VISUAL[stateFor(credential)] : null
  const title = credential ? accountLabel(credential) : `#${credentialId}`

  const records = recordsData?.records ?? []
  const pageIps = records.map((r) => r.clientIp).filter((ip): ip is string => !!ip)
  const geoMap = useIpGeo(pageIps)
  const totalRequests = recordsData?.total ?? 0
  const totalPages = Math.max(1, recordsData?.totalPages ?? 1)

  const todayRequests = todaySummary?.totalRequests ?? 0

  // 全量总计：与该页「总请求数」同口径，只统计仍留存于明细缓冲的记录
  const totalInput = usageSummary?.totalInputTokens ?? 0
  const totalOutput = usageSummary?.totalOutputTokens ?? 0
  const totalTokens = totalInput + totalOutput
  const totalCost = usageSummary?.totalCost ?? 0
  const totalCredits = usageSummary?.totalCredits ?? 0
  const hasUsageSummary = usageSummary !== undefined
  const summaryRequests = usageSummary?.totalRequests ?? 0
  const avgCredits = summaryRequests > 0 ? totalCredits / summaryRequests : 0
  const tokenHint = hasUsageSummary
    ? t('dailyStats.totalTokensHint', {
        input: formatCompactToken(totalInput),
        output: formatCompactToken(totalOutput),
      })
    : '—'
  const tokenHintExact = hasUsageSummary
    ? t('dailyStats.totalTokensHint', {
        input: formatTokenCount(totalInput),
        output: formatTokenCount(totalOutput),
      })
    : '—'

  // refetch 默认不抛异常，失败只体现在返回结果上，须显式检查（与 API Key 详情页同口径）。
  // 明细与两个汇总查询一并刷新，避免同屏数据时间点不一致；refreshing 重入锁与
  // daily-detail / daily-stats 两页同口径，防止进行期间重复触发并发请求
  const handleRefresh = async () => {
    setRefreshing(true)
    try {
      const [, ...results] = await Promise.all([
        queryClient.invalidateQueries({ queryKey: ['usageByModel'] }),
        refetch(),
        summaryQuery.refetch(),
        todayQuery.refetch(),
        refetchModels(),
      ])
      const failed = results.find((result) => result.isError)
      if (failed) {
        toast.error(extractErrorMessage(failed.error))
        return
      }
      toast.success(t('apiKeys.toastLogRefreshed'))
    } catch (error) {
      toast.error(extractErrorMessage(error))
    } finally {
      setRefreshing(false)
    }
  }

  return (
    <div className="flex h-[calc(100vh-56px)] min-h-[480px] flex-col">
      {/* 页头（设计稿 .head）：三级面包屑 + 返回钮 + 序号副标题 + 右侧状态标签与刷新 */}
      <PageHead
        crumb={[t('dashboard.navMain'), t('dashboard.navCredentials'), title]}
        title={title}
        note={<code className="font-mono">#{credentialId}</code>}
        onBack={onBack}
        actions={
          <>
            {visual && (
              <span className={`${TAG} ${visual.tagClass}`}>
                <span className={`size-[5px] flex-none rounded-full ${visual.pipClass}`} aria-hidden="true" />
                {t(visual.labelKey)}
              </span>
            )}
            <DownloadCsvButton onDownload={() => downloadCredentialUsageRecordsCsv(credentialId, model)} />
            <Button variant="outline" onClick={handleRefresh} disabled={isLoading || refreshing}>
              <RotateCw className={isLoading || refreshing ? 'animate-spin' : ''} aria-hidden="true" />
              {t('common.refresh')}
            </Button>
          </>
        }
      />

      {/* 指标条（设计稿 .metrics）：主值统一 ink 色，费用/积分不再单独染色 */}
      <MetricsBar cols={5}>
        <Metric label={t('common.statTotalRequests')} icon={<Activity />}>
          <MetricValue value={totalRequests.toLocaleString(localeTag())} />
          <MetricFoot className="min-w-0">
            <span className="min-w-0 truncate">
              {t('common.pageInfoSimple', { current: page, total: totalPages })}
            </span>
          </MetricFoot>
        </Metric>
        <Metric label={t('dailyStats.metricTotalTokensLabel')} icon={<Cpu />}>
          <MetricValue value={hasUsageSummary ? formatCompactToken(totalTokens) : '—'} />
          <MetricFoot className="min-w-0">
            <span className="min-w-0 truncate" title={tokenHintExact}>
              {tokenHint}
            </span>
          </MetricFoot>
        </Metric>
        <Metric label={t('dailyStats.metricTotalCreditsLabel')} icon={<Coins />}>
          <MetricValue
            value={hasUsageSummary ? creditsText(totalCredits) : '—'}
            unit={t('dailyStats.unitCredits')}
          />
          <MetricFoot className="min-w-0">
            <span className="min-w-0 truncate">
              {hasUsageSummary && summaryRequests > 0
                ? t('dailyStats.avgCreditsPerRequest', { value: creditsText(avgCredits) })
                : '—'}
            </span>
          </MetricFoot>
        </Metric>
        <Metric label={t('dailyStats.metricTotalCostLabel')} icon={<DollarSign />}>
          <MetricValue value={hasUsageSummary ? formatCost(totalCost) : '—'} />
          <MetricFoot className="min-w-0">
            <span className="min-w-0 truncate" title={t('dailyStats.totalCostHint')}>
              {t('dailyStats.totalCostHint')}
            </span>
          </MetricFoot>
        </Metric>
        <Metric label={t('credentials.todayCredits')} icon={<Calendar />}>
          <MetricValue
            value={creditsText(todaySummary?.totalCredits ?? 0)}
            unit={t('dailyStats.unitCredits')}
          />
          <MetricFoot className="min-w-0">
            <span className="min-w-0 truncate">
              {t('credentials.todayRequestsCount', { count: todayRequests })}
            </span>
          </MetricFoot>
        </Metric>
      </MetricsBar>

      {modelsError && (
        <p role="alert" className="pb-2 text-[11.5px] text-danger">
          {t('dailyStats.modelOptionsFailed')}
        </p>
      )}

      {/* 逐模型用量（可折叠面板，聚合与表格结构在 ModelAggPanel 内） */}
      <ModelAggPanel filter={{ credentialId, model }} />

      {/* 请求日志（.panel + .tscroll + .panel-foot） */}
      <div className="mt-[15px] flex min-h-0 flex-1 flex-col">
        <h3 className={PANEL_TITLE}>{t('common.requestLog')}</h3>
        <section className={`${PANEL} flex min-h-0 flex-1 flex-col`}>
          <TableScroll className="relative min-h-0 flex-1 overflow-y-auto">
            <UsageLogTable
              records={records}
              geoMap={geoMap}
              isLoading={isLoading}
              modelFilter={modelFilter}
            />
          </TableScroll>

          {/* 面板脚（设计稿 .panel-foot）：右区计数 + 页码 + 每页条数；服务端分页 */}
          <div className={PANEL_FOOT}>
            <div className="ml-auto flex flex-none items-center gap-2">
              <span>{t('apiKeys.footRecords', { count: totalRequests })}</span>
              {totalRequests > 0 && (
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
