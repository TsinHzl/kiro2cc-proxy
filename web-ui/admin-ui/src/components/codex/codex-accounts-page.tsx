// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { ReactNode } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { Activity, FileText, Gauge, Hash, RefreshCw, SearchX, Sparkles, Upload, UserRoundPlus } from 'lucide-react'
import { BatchImportIcon } from '@/components/dashboard/credential-action-bar'
import { toast } from '@/lib/toast'
import { refreshCodexUsage } from '@/api/codex'
import { CodexIcon } from '@/components/brand-icons'
import { PageHead } from '@/components/page-head'
import { Button } from '@/components/ui/button'
import { CodexFileDialog } from './codex-file-dialog'
import { Card, CardContent } from '@/components/ui/card'
import { confirmDialog } from '@/components/ui/confirm-dialog'
import { Metric, MetricBody, MetricFoot, MetricAside, MetricValue, MetricsBar, Ring, StatusDot } from '@/components/metrics'
import { SearchBox, Segmented, Toolbar, UpdatedAgo, type SegmentedOption } from '@/components/toolbar'
import { DataCheckbox, FOOT_BTN, PANEL, PANEL_FOOT, Pager, TH_BASE, TableScroll } from '@/components/table-kit'
import { ACTION_BTN, ACTION_BTN_PRIMARY } from '@/components/dashboard/panel-constants'
import { CodexAccountRow } from '@/components/codex/codex-account-row'
import { CodexAddAccountDialog } from '@/components/codex/codex-add-account-dialog'
import { CodexTestDialog } from '@/components/codex/codex-test-dialog'
import { CodexUsageDialog } from './codex-usage-dialog'
import { CodexBalanceDialog } from './codex-balance-dialog'
import {
  useCodexAccounts,
  useDeleteCodexAccount,
  useRefreshCodexUsage,
  useSetCodexDisabled,
} from '@/hooks/use-codex'
import { formatCompactToken } from '@/lib/locale'
import { cn, extractErrorMessage } from '@/lib/utils'
import type { CodexAccount } from '@/types/codex'

type StatusFilter = 'all' | 'active' | 'rate_limited' | 'abnormal' | 'disabled'

const ITEMS_PER_PAGE = 50
/** 列宽：账号列 auto 吃掉剩余宽度 */
const COLUMN_WIDTHS: (number | undefined)[] = [32, 34, undefined, 132, 120, 164, 120, 190, 223]
const COLUMNS: { labelKey: string; num?: boolean }[] = [
  { labelKey: 'credentials.colId' },
  { labelKey: 'credentials.colAccount' },
  { labelKey: 'credentials.colState' },
  { labelKey: 'credentials.colPlan' },
  { labelKey: 'codex.colToday' },
  { labelKey: 'codex.colRequests', num: true },
  { labelKey: 'codex.colUsage' },
  { labelKey: 'credentials.colOps', num: true },
]

function filterOf(account: CodexAccount): Exclude<StatusFilter, 'all'> {
  if (account.status === 'unauthorized' || account.status === 'error') return 'abnormal'
  return account.status
}

/** 账号占用的额度百分比：5h 与 7d 取较高者 */
function usedPercent(account: CodexAccount): number | null {
  const values = [account.usage.percent5h, account.usage.percent7d].filter((v): v is number => v !== null)
  return values.length > 0 ? Math.max(...values) : null
}

/** Codex 账号管理：开关开启后挂在「账号管理」页的 Codex 标签下 */
export function CodexAccountsPage({
  onOpenDocs,
  crumbExtra,
}: {
  onOpenDocs: () => void
  /** 注入面包屑行右侧的附加控件（如 Kiro / Codex 切换 Tab） */
  crumbExtra?: ReactNode
}) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const { data, isLoading, isError, error, dataUpdatedAt } = useCodexAccounts(true)
  const accounts = useMemo(() => data?.accounts ?? [], [data])
  const [search, setSearch] = useState('')
  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all')
  const [page, setPage] = useState(1)
  const [selectedRaw, setSelected] = useState<Set<number>>(new Set())
  // 已删除的账号（单行删除、其他页面操作）不能继续留在选中集合里，否则页脚计数与批量操作会带上它们
  const selected = useMemo(() => {
    const live = new Set(accounts.map((a) => a.id))
    return new Set([...selectedRaw].filter((id) => live.has(id)))
  }, [selectedRaw, accounts])
  const [addOpen, setAddOpen] = useState(false)
  const [fileMode, setFileMode] = useState<'import' | 'export' | null>(null)
  const [testId, setTestId] = useState<number | null>(null)
  const [usage, setUsage] = useState<CodexAccount | null>(null)
  const current = usage && accounts.find(a => a.id === usage.id && a.createdAt === usage.createdAt)
  const [balance, setBalance] = useState<Pick<CodexAccount, 'id' | 'createdAt'> | null>(null)
  const detail = balance && accounts.find(a => a.id === balance.id && a.createdAt === balance.createdAt)
  const [probe, setProbe] = useState<{ current: number; total: number } | null>(null)
  const setDisabled = useSetCodexDisabled()
  const remove = useDeleteCodexAccount()
  const refreshUsage = useRefreshCodexUsage()

  const searched = useMemo(() => {
    const q = search.trim().toLowerCase()
    if (!q) return accounts
    return accounts.filter(
      (a) =>
        a.email.toLowerCase().includes(q) ||
        a.chatgptAccountId.toLowerCase().includes(q) ||
        String(a.id).includes(q),
    )
  }, [accounts, search])

  const counts = useMemo(() => {
    const result: Record<StatusFilter, number> = { all: searched.length, active: 0, rate_limited: 0, abnormal: 0, disabled: 0 }
    searched.forEach((a) => (result[filterOf(a)] += 1))
    return result
  }, [searched])

  const visible = useMemo(
    () => (statusFilter === 'all' ? searched : searched.filter((a) => filterOf(a) === statusFilter)),
    [searched, statusFilter],
  )
  const totalPages = Math.max(1, Math.ceil(visible.length / ITEMS_PER_PAGE))
  const currentPage = Math.min(page, totalPages)
  const start = (currentPage - 1) * ITEMS_PER_PAGE
  const paged = visible.slice(start, start + ITEMS_PER_PAGE)
  const allPagedSelected = paged.length > 0 && paged.every((a) => selected.has(a.id))
  const somePagedSelected = !allPagedSelected && paged.some((a) => selected.has(a.id))
  const isFiltered = search.trim() !== '' || statusFilter !== 'all'

  // 指标条
  const enabledCount = accounts.filter((a) => !a.disabled).length
  const abnormalCount = accounts.filter((a) => filterOf(a) === 'abnormal').length
  const limitedCount = accounts.filter((a) => a.status === 'rate_limited').length
  const todayRequests = accounts.reduce((sum, a) => sum + a.todayRequests, 0)
  const todayTokens = accounts.reduce((sum, a) => sum + a.todayTokens, 0)
  const totalErrors = accounts.reduce((sum, a) => sum + a.errorRequests, 0)
  const totalSuccess = accounts.reduce((sum, a) => sum + a.successRequests, 0)
  const inputTokens = accounts.reduce((sum, a) => sum + a.inputTokens, 0)
  const outputTokens = accounts.reduce((sum, a) => sum + a.outputTokens, 0)
  const sampled = accounts.filter((a) => !a.disabled).flatMap((a) => usedPercent(a) ?? [])
  const avgUsed = sampled.length > 0 ? sampled.reduce((sum, v) => sum + v, 0) / sampled.length : null
  const todayUsedSum = accounts
    .filter((a) => !a.disabled)
    .reduce((sum, a) => sum + (a.todayPercent7d != null && Number.isFinite(a.todayPercent7d) ? a.todayPercent7d : 0), 0)
  const hasTodayUsed = accounts.some(
    (a) => !a.disabled && a.todayPercent7d != null && Number.isFinite(a.todayPercent7d),
  )
  const avgTodayUsed = hasTodayUsed && sampled.length > 0 ? todayUsedSum / sampled.length : null

  const toggleSelect = (id: number) =>
    setSelected((prev) => {
      const next = new Set(prev)
      if (!next.delete(id)) next.add(id)
      return next
    })
  const toggleSelectPage = () =>
    setSelected((prev) => {
      const next = new Set(prev)
      paged.forEach((a) => (allPagedSelected ? next.delete(a.id) : next.add(a.id)))
      return next
    })
  const clearFilters = () => {
    setSearch('')
    setStatusFilter('all')
  }

  /** 逐个拉取启用账号的额度，避免瞬时并发 */
  const handleRefreshAll = async () => {
    const targets = accounts.filter((a) => !a.disabled)
    if (targets.length === 0) {
      toast.error(t('codex.toastNoEnabled'))
      return
    }
    let failed = 0
    for (let i = 0; i < targets.length; i++) {
      setProbe({ current: i, total: targets.length })
      try {
        await refreshCodexUsage(targets[i].id)
      } catch {
        failed += 1
      }
    }
    setProbe(null)
    await queryClient.invalidateQueries({ queryKey: ['codexAccounts'] })
    if (failed === 0) toast.success(t('codex.toastRefreshAllDone', { count: targets.length }))
    else toast.warning(t('codex.toastRefreshAllPartial', { success: targets.length - failed, fail: failed }))
  }

  const forEachSelected = async (action: (id: number) => Promise<unknown>) => {
    const ids = [...selected]
    const results = await Promise.allSettled(ids.map(action))
    const failed = results.filter((r) => r.status === 'rejected').length
    if (failed === 0) toast.success(t('codex.toastBatchDone', { count: ids.length }))
    else toast.warning(t('codex.toastBatchPartial', { success: ids.length - failed, fail: failed }))
    setSelected(new Set())
  }

  const handleBatchDelete = async () => {
    if (!(await confirmDialog(t('codex.confirmDeleteSelected', { count: selected.size })))) return
    await forEachSelected((id) => remove.mutateAsync(id))
  }

  const handleBatchDisabled = (disabled: boolean) =>
    forEachSelected((id) => setDisabled.mutateAsync({ id, disabled }))

  const handleBatchRefresh = () => forEachSelected((id) => refreshUsage.mutateAsync(id))

  const options: SegmentedOption<StatusFilter>[] = [
    { key: 'all', label: t('credentials.filterAll'), count: counts.all },
    { key: 'active', label: t('codex.status.active'), pipClass: 'bg-ok', count: counts.active },
    { key: 'rate_limited', label: t('codex.status.rate_limited'), pipClass: 'bg-warn', count: counts.rate_limited },
    { key: 'abnormal', label: t('credentials.filterAbnormal'), pipClass: 'bg-danger', count: counts.abnormal },
    { key: 'disabled', label: t('credentials.filterDisabled'), pipClass: 'bg-ink-3', count: counts.disabled },
  ]

  return (
    <>
      <PageHead
        crumb={[t('dashboard.navMain'), t('dashboard.navCredentials')]}
        title={t('codex.title')}
        crumbExtra={crumbExtra}
        note={t('codex.subtitle')}
        actions={
          <button
            type="button"
            onClick={onOpenDocs}
            className="group inline-flex h-[31px] items-center gap-1.5 rounded-[7px] px-[11px] text-[12.5px] font-medium text-ink-2 transition-colors hover:bg-surface-3 hover:text-ink"
          >
            <FileText className="h-3.5 w-3.5 text-ink-3 transition-colors group-hover:text-ink-2" />
            {t('dashboard.navDocs')}
          </button>
        }
      />
      <div className="mb-[15px]">
        <MetricsBar cols={4}>
          <Metric label={t('codex.metricPoolLabel')} icon={<Hash />}>
            <MetricBody>
              <MetricValue value={String(accounts.length)} unit={t('credentials.metricPoolUnit')} />
            </MetricBody>
            <MetricFoot>
              <StatusDot tone={abnormalCount > 0 ? 'muted' : 'ok'} />
              <span>
                <b className="font-medium text-ink-2">{enabledCount}</b> {t('credentials.metricEnabled')}
              </span>
              {limitedCount > 0 && (
                <span className="font-semibold text-warn">{t('codex.metricLimited', { count: limitedCount })}</span>
              )}
              {abnormalCount > 0 && (
                <span className="font-semibold text-danger">{t('credentials.metricAbnormal', { count: abnormalCount })}</span>
              )}
            </MetricFoot>
          </Metric>
          <Metric label={t('codex.metricUsageLabel')} icon={<Gauge />}>
            <MetricBody>
              <MetricValue value={avgUsed === null ? '—' : `${avgUsed.toFixed(1)}%`} />
            </MetricBody>
            <MetricFoot className="pr-[80px]">
              {avgUsed === null ? (
                t('codex.metricUsageHint')
              ) : (
                <>
                  <span
                    className="min-w-0 truncate"
                    title={t('codex.metricUsageSampled', { count: sampled.length })}
                  >
                    {t('codex.metricUsageSampled', { count: sampled.length })}
                  </span>
                  <span aria-hidden="true" className="h-[9px] w-[0.5px] shrink-0 bg-hairline-2" />
                  <span className="shrink-0">
                    {t('codex.metricTodayUsage', {
                      value: avgTodayUsed === null ? '—' : `${avgTodayUsed.toFixed(1)}%`,
                    })}
                  </span>
                </>
              )}
            </MetricFoot>
            {avgUsed !== null && (
              <MetricAside>
                <Ring percent={100 - Math.min(100, avgUsed)}>
                  <span className="text-[14px] font-bold leading-none tracking-[-0.02em] tabular-nums text-ink">
                    {Math.round(avgUsed)}%
                  </span>
                </Ring>
              </MetricAside>
            )}
          </Metric>
          <Metric label={t('codex.metricRequestsLabel')} icon={<Activity />}>
            <MetricBody>
              <MetricValue value={todayRequests.toLocaleString()} />
            </MetricBody>
            <MetricFoot className="truncate">
              <StatusDot tone={totalErrors > 0 ? 'muted' : 'ok'} />
              <span>
                {t('credentials.metricFailPrefix')} <b className="font-medium text-ink-2">{totalErrors}</b>
              </span>
              <span>
                {t('codex.metricSuccessPrefix')} <b className="font-medium text-ink-2">{totalSuccess.toLocaleString()}</b>
              </span>
            </MetricFoot>
          </Metric>
          <Metric label={t('codex.metricTokensLabel')} icon={<Sparkles />}>
            <MetricBody>
              <MetricValue value={formatCompactToken(todayTokens)} />
            </MetricBody>
            <MetricFoot className="truncate">
              <span>
                {t('codex.metricInput')} <b className="font-medium text-ink-2">{formatCompactToken(inputTokens)}</b>
              </span>
              <span>
                {t('codex.metricOutput')} <b className="font-medium text-ink-2">{formatCompactToken(outputTokens)}</b>
              </span>
            </MetricFoot>
          </Metric>
        </MetricsBar>
      </div>

      <div className="flex min-h-0 flex-1 flex-col space-y-4">
        <div className="flex shrink-0 flex-wrap items-center gap-[7px]">
          {accounts.length > 0 && (
            <button
              type="button"
              onClick={handleRefreshAll}
              disabled={probe !== null}
              aria-label={t('common.refresh')}
              className={ACTION_BTN}
            >
              <RefreshCw className={probe ? 'animate-spin' : ''} />
              <span className="hidden sm:inline">
                {probe
                  ? t('dashboard.queryingProgress', { current: probe.current, total: probe.total })
                  : t('common.refresh')}
              </span>
            </button>
          )}
          <Button variant="outline" onClick={() => setFileMode('import')} aria-label={t('codex.import')}>
            <BatchImportIcon />
            <span className="hidden sm:inline">{t('codex.import')}</span>
          </Button>
          <Button
            variant="outline"
            onClick={() => setFileMode('export')}
            disabled={!accounts.length}
            aria-label={t('codex.export')}
          >
            <Upload aria-hidden="true" />
            <span className="hidden sm:inline">{t('codex.export')}</span>
          </Button>
          <button
            type="button"
            onClick={() => setAddOpen(true)}
            aria-label={t('codex.addAccount')}
            className={`${ACTION_BTN_PRIMARY} ml-auto`}
          >
            <UserRoundPlus />
            <span className="hidden sm:inline">{t('codex.addAccount')}</span>
          </button>
        </div>

        <Toolbar>
          <SearchBox
            value={search}
            onChange={setSearch}
            placeholder={t('codex.searchPlaceholder')}
            clearLabel={t('credentials.searchClear')}
          />
          <Segmented
            value={statusFilter}
            onChange={setStatusFilter}
            groupLabel={t('credentials.filterGroupLabel')}
            options={options}
          />
          <UpdatedAgo dataUpdatedAt={dataUpdatedAt} />
        </Toolbar>

        {isLoading ? (
          <div className="py-14 text-center text-[12.5px] text-ink-3">{t('common.loading')}</div>
        ) : isError ? (
          <div className="py-14 text-center text-[12.5px] text-danger">
            {t('common.loadFailed')}: {extractErrorMessage(error)}
          </div>
        ) : accounts.length === 0 ? (
          <Card>
            <CardContent className="flex flex-col items-center px-4 py-8 text-center sm:py-10">
              <span className="grid size-14 place-items-center rounded-[16px] bg-surface-3 text-ink-2">
                <CodexIcon className="size-8" aria-hidden="true" />
              </span>
              <h2 className="mt-4 text-[17px] font-semibold leading-[1.2] tracking-[-.025em] text-ink">{t('codex.empty')}</h2>
              <p className="mt-2 text-[12.5px] text-ink-2">{t('codex.emptyHint')}</p>
              <div className="mt-5">
                <button type="button" onClick={() => setAddOpen(true)} className={ACTION_BTN_PRIMARY}>
                  <UserRoundPlus />
                  {t('codex.addAccount')}
                </button>
              </div>
            </CardContent>
          </Card>
        ) : (
          <section className={`flex min-h-0 flex-1 flex-col ${PANEL}`}>
            <TableScroll className="relative min-h-0 flex-1 overflow-y-auto">
              <table className="w-full border-separate border-spacing-0">
                <colgroup>
                  {COLUMN_WIDTHS.map((width, index) => (
                    <col key={index} style={width ? { width } : undefined} />
                  ))}
                </colgroup>
                <thead>
                  <tr>
                    <th className={TH_BASE}>
                      <DataCheckbox
                        checked={allPagedSelected}
                        indeterminate={somePagedSelected}
                        disabled={paged.length === 0}
                        onToggle={toggleSelectPage}
                        label={t('credentials.selectPage')}
                      />
                    </th>
                    {COLUMNS.map((col) => (
                      <th key={col.labelKey} className={cn(TH_BASE, col.labelKey === 'credentials.colId' && 'px-1.5', col.num && 'text-right')}>
                        {t(col.labelKey)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody className="[&_tr:last-child>td]:border-b-0">
                  {paged.length === 0 ? (
                    <tr>
                      <td colSpan={COLUMN_WIDTHS.length} className="px-3 py-14">
                        <div className="flex flex-col items-center gap-2.5 text-ink-3">
                          <SearchX className="size-6" aria-hidden="true" />
                          <span className="text-[12.5px]">{t('credentials.emptyFiltered')}</span>
                          {isFiltered && (
                            <button
                              type="button"
                              onClick={clearFilters}
                              className="rounded-[6px] border border-transparent bg-surface bg-control-glass px-2.5 py-1 text-[11.5px] font-medium text-ink-2 shadow-hair transition-colors hover:bg-surface-2 hover:text-ink"
                            >
                              {t('credentials.clearFilters')}
                            </button>
                          )}
                        </div>
                      </td>
                    </tr>
                  ) : (
                    paged.map((account, index) => (
                      <CodexAccountRow
                        key={account.id}
                        account={account}
                        sequence={start + index + 1}
                        selected={selected.has(account.id)}
                        onToggleSelect={() => toggleSelect(account.id)}
                        onTest={setTestId}
                        onUsage={setUsage}
                        onBalance={({ id, createdAt }) => setBalance({ id, createdAt })}
                      />
                    ))
                  )}
                </tbody>
              </table>
            </TableScroll>
            <div className={PANEL_FOOT}>
              {selected.size > 0 && (
                <>
                  <span className="flex-none">{t('dashboard.selectedCount', { count: selected.size })}</span>
                  <button type="button" className={FOOT_BTN} onClick={handleBatchRefresh}>
                    {t('codex.batchRefresh')}
                  </button>
                  <button type="button" className={FOOT_BTN} onClick={() => handleBatchDisabled(false)}>
                    {t('codex.batchEnable')}
                  </button>
                  <button type="button" className={FOOT_BTN} onClick={() => handleBatchDisabled(true)}>
                    {t('codex.batchDisable')}
                  </button>
                  <button
                    type="button"
                    className={`${FOOT_BTN} text-danger hover:bg-danger-soft hover:text-danger`}
                    onClick={handleBatchDelete}
                  >
                    {t('dashboard.batchDelete')}
                  </button>
                  <button type="button" className={FOOT_BTN} onClick={() => setSelected(new Set())}>
                    {t('dashboard.deselectAll')}
                  </button>
                </>
              )}
              <div className="ml-auto flex flex-none items-center gap-2">
                <span>{t(isFiltered ? 'credentials.footFiltered' : 'credentials.footTotal', { count: visible.length })}</span>
                {visible.length > 0 && (
                  <>
                    <Pager page={currentPage} totalPages={totalPages} onPage={setPage} />
                    <span>{t('credentials.footPerPage', { size: ITEMS_PER_PAGE })}</span>
                  </>
                )}
              </div>
            </div>
          </section>
        )}
      </div>

      {fileMode && (
        <CodexFileDialog mode={fileMode} accounts={accounts} selected={selected} onClose={() => setFileMode(null)} />
      )}
      <CodexAddAccountDialog open={addOpen} onOpenChange={setAddOpen} />
      <CodexTestDialog accountId={testId} onClose={() => setTestId(null)} />
      {current && <CodexUsageDialog account={current} onClose={() => setUsage(null)} />}
      {detail && <CodexBalanceDialog account={detail} onClose={() => setBalance(null)} />}
    </>
  )
}
