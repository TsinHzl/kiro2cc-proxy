// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState, useEffect, useMemo, useRef, useCallback } from 'react'
import {Server, Key, Settings, BarChart2, ScrollText, Boxes, Palette, Menu, MessageSquare, Image as ImageIcon} from 'lucide-react'
import { useQueryClient } from '@tanstack/react-query'
import { toast } from '@/lib/toast'
import { useTranslation } from 'react-i18next'
import { storage } from '@/lib/storage'
import { Card, CardContent } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { type AccountStatusFilter } from '@/components/account-toolbar'
import { ApiKeysPanel } from '@/components/api-keys-panel'
import { CodexAccountsPage } from '@/components/codex/codex-accounts-page'
import { CodexIcon } from '@/components/brand-icons'
import { Segmented } from '@/components/toolbar'
import { useCodexAccounts, useCodexEnabled } from '@/hooks/use-codex'
import { ApiKeyDetailPage } from '@/components/api-key-detail-page'
import { CredentialDetailPage } from '@/components/credential-detail-page'
import { ThrottleLogPage } from '@/components/throttle-log-page'
import { FailureLogPage } from '@/components/failure-log-page'
import { SettingsPanel } from '@/components/settings-panel'
import { LogViewerPage } from '@/components/log-viewer-page'
import { DocsPage } from '@/components/docs-page'
import { useCredentials, useApiKeys, useDeleteCredential, useResetFailure, useRpm, useDailyUsage, useServerInfo, useUiPreferences, useUpdateUiPreferences, useRefreshModelCounts } from '@/hooks/use-credentials'
import { useTheme } from '@/hooks/use-theme'
import { useReturnRefresh } from '@/hooks/use-return-refresh'
import { useNowTick } from '@/hooks/use-now-tick'
import { cstDateString, type CustomRange } from '@/components/daily-shared'
import { DailyStatsPage, type RangeKey } from '@/components/daily-stats-page'
import { DailySummaryPage, type SummaryRangeKey } from '@/components/daily-summary-page'
import { ModelListPage } from '@/components/model-list-page'
import { TestConnectionDialog } from '@/components/test-connection-dialog'
import { AccountUsageDialog } from '@/components/account-usage-dialog'
import { PlaygroundPage } from '@/components/playground/playground-page'
import { ChangelogPage } from '@/components/changelog-page'
import { SystemPromptsPage } from '@/components/system-prompts-page'
import { ThemeSettingsPage } from '@/components/theme-settings-page'
import { DailyDetailPage } from '@/components/daily-detail-page'
import { exportCredentials, setBatchCredentialDisabled } from '@/api/credentials'
import { extractErrorMessage } from '@/lib/utils'
import {
  accountLabel,
  accountStateGroup,
  batchSetDisabled,
  crossedAccountExpiry,
  deriveAccountState,
  remainingSelection,
  type AccountStateFor,
  sortCredentials,
  type AccountSortKey,
  type SortDirection,
} from '@/lib/account-state'
import type { ApiKeyItem, UsageSource } from '@/types/api'
import { Sidebar } from '@/components/dashboard/sidebar'
import { CredentialList } from '@/components/dashboard/credential-list'
import { type VerifyResult } from '@/components/batch-verify-dialog'
import { DashboardDialogs } from '@/components/dashboard/dialogs'
import { confirmDialog } from '@/components/ui/confirm-dialog'
import { DashboardHeadMetrics } from '@/components/dashboard/head-metrics'
import { useBalanceFetcher } from '@/components/dashboard/use-balance-fetcher'
import { ImageStudioPage } from '@/components/image-studio/image-studio-page'
import { type DashboardTab, buildMainNavItems, resolveDashboardTabAfterCodexToggle } from '@/components/dashboard/dashboard-nav'
import { ACCOUNT_SORT_STORAGE_KEY, ACCOUNT_SORT_STORAGE_KEY_DIR, CREDITS_DELTA_MIN_BASE, SIDEBAR_MOTION_BASE, readStoredSidebarCollapsed, writeStoredSidebarCollapsed } from '@/components/dashboard/panel-constants'

interface DashboardProps {
  onLogout: () => void
}

export function Dashboard({ onLogout }: DashboardProps) {
  const { t } = useTranslation()
  const { theme, toggleTheme } = useTheme()
  const [activeTab, setActiveTab] = useState<DashboardTab>('credentials')
  const [sidebarCollapsed, setSidebarCollapsed] = useState<boolean>(readStoredSidebarCollapsed)
  const [isDesktop, setIsDesktop] = useState<boolean>(() =>
    typeof window !== 'undefined' ? window.matchMedia('(min-width: 768px)').matches : true,
  )
  const [mobileNavOpen, setMobileNavOpen] = useState(false)
  useEffect(() => {
    const mql = window.matchMedia('(min-width: 768px)')
    setIsDesktop(mql.matches)
    const onChange = (e: MediaQueryListEvent) => {
      setIsDesktop(e.matches)
      if (e.matches) setMobileNavOpen(false)
    }
    mql.addEventListener('change', onChange)
    return () => mql.removeEventListener('change', onChange)
  }, [])
  useEffect(() => {
    if (!mobileNavOpen) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setMobileNavOpen(false)
    }
    window.addEventListener('keydown', onKey)
    const prevOverflow = document.body.style.overflow
    document.body.style.overflow = 'hidden'
    return () => {
      window.removeEventListener('keydown', onKey)
      document.body.style.overflow = prevOverflow
    }
  }, [mobileNavOpen])
  const [detailKeyId, setDetailKeyId] = useState<number | null>(null)
  const [detailCredentialId, setDetailCredentialId] = useState<number | null>(null)
  const [throttleLogCredentialId, setThrottleLogCredentialId] = useState<number | null>(null)
  const [failureLogCredentialId, setFailureLogCredentialId] = useState<number | null>(null)
  const [selectedCredentialId, setSelectedCredentialId] = useState<number | null>(null)
  const [balanceDialogOpen, setBalanceDialogOpen] = useState(false)
  const [modelsDialogOpen, setModelsDialogOpen] = useState(false)
  const [modelsCredentialId, setModelsCredentialId] = useState<number | null>(null)
  const [testConnectionCredentialId, setTestConnectionCredentialId] = useState<number | null>(null)
  const [usageCredentialId, setUsageCredentialId] = useState<number | null>(null)
  const [kiroSocialDialogOpen, setKiroSocialDialogOpen] = useState(false)
  const [kiroDeviceDialogOpen, setKiroDeviceDialogOpen] = useState(false)
  const [kiroLoginChoiceOpen, setKiroLoginChoiceOpen] = useState(false)
  const [batchImportDialogOpen, setBatchImportDialogOpen] = useState(false)
  const [exportDialogOpen, setExportDialogOpen] = useState(false)
  const [rawSelectedIds, setSelectedIds] = useState<Set<number>>(new Set())
  // 只跟踪本批仍可清理的勾选；取消勾选后即使重选，也不再属于旧批次。
  const statusBatch = useRef<Set<number> | null>(null)
  useEffect(() => () => { statusBatch.current = null }, [])
  const [batchBusy, setBatchBusy] = useState(false)
  const [verifyDialogOpen, setVerifyDialogOpen] = useState(false)
  const [verifying, setVerifying] = useState(false)
  const [verifyProgress, setVerifyProgress] = useState({ current: 0, total: 0 })
  const [verifyResults, setVerifyResults] = useState<Map<number, VerifyResult>>(new Map())
  const [queryingInfo, setQueryingInfo] = useState(false)
  const [queryInfoProgress, setQueryInfoProgress] = useState({ current: 0, total: 0 })
  const [dailyView, setDailyView] = useState<string | null>(null)
  const [dailyFromSidebar, setDailyFromSidebar] = useState(false)
  const [dailyRange, setDailyRange] = useState<RangeKey>('today')
  const [dailyCustomRange, setDailyCustomRange] = useState<CustomRange | null>(null)
  // 日明细页的返回目标：从「每日统计」汇总页下钻 → 回汇总页；其余路径 → 回使用日志页
  const [dailyDetailFromSummary, setDailyDetailFromSummary] = useState(false)
  // 使用日志页的 API Key / 账号 / 来源 / 模型过滤：与区间同层持有，切换 tab 后返回仍保持
  const [dailyApiKeyId, setDailyApiKeyId] = useState<number | null>(null)
  const [dailyCredentialId, setDailyCredentialId] = useState<number | null>(null)
  const [dailySource, setDailySource] = useState<UsageSource | null>(null)
  const [dailyModel, setDailyModel] = useState<string | null>(null)
  const [dailyIp, setDailyIp] = useState<string | null>(null)
  // 每日统计汇总页的区间选择：提升持有，下钻日明细返回后保持
  const [dailySummaryRange, setDailySummaryRange] = useState<SummaryRangeKey>('7')
  const [dailySummaryCustomRange, setDailySummaryCustomRange] = useState<CustomRange | null>(null)
  // 单账号重查余额的防重入标记（见 handleRefetchBalance）
  const refetchingBalanceIds = useRef<Set<number>>(new Set())
  const [currentPage, setCurrentPage] = useState(1)
  const [searchQuery, setSearchQuery] = useState('')
  const [statusFilter, setStatusFilter] = useState<AccountStatusFilter>('all')
  // 排序状态持久化到 localStorage：刷新（含 cmd+shift+r）后仍保持用户上次点击的排序；
  // sortKey 为 null 表示默认排序（后端返回顺序）
  const [sortKey, setSortKey] = useState<AccountSortKey | null>(() => {
    const raw = localStorage.getItem(ACCOUNT_SORT_STORAGE_KEY)
    return raw === 'account' || raw === 'remaining' ? raw : null
  })
  const [sortDir, setSortDir] = useState<SortDirection>(() =>
    localStorage.getItem(ACCOUNT_SORT_STORAGE_KEY_DIR) === 'desc' ? 'desc' : 'asc',
  )
  // 设计稿表体内滚 + 页脚显示「每页 50」
  const itemsPerPage = 50
  const queryClient = useQueryClient()
  const { data, isLoading, error, refetch, dataUpdatedAt } = useCredentials()
  const { data: serverInfo, isError: serverInfoError } = useServerInfo()
  const { data: apiKeys } = useApiKeys()
  const { data: rpmData } = useRpm()
  const { mutate: deleteCredential } = useDeleteCredential()
  const { mutate: resetFailure } = useResetFailure()
  const { mutate: refreshModelCounts } = useRefreshModelCounts()
  // 账号管理页的 Kiro 指标只统计 Kiro 账号记录；Codex 记录由 Codex 标签单独汇总
  const { data: dailyUsageData } = useDailyUsage({ source: 'kiro' })
  const { data: codexEnabledData } = useCodexEnabled()
  // 账号管理页的数据源：Codex 开关开启时多出一个 Codex 标签，关闭时页面与此前完全一致
  const [provider, setProvider] = useState<'kiro' | 'codex'>('kiro')
  const codexOn = codexEnabledData?.enabled === true

  // 生图页仅在 codexEnabled 开启时可用：运行中关闭开关时回退到账号管理页并清空各详情子视图状态
  useEffect(() => {
    const nextTab = resolveDashboardTabAfterCodexToggle(activeTab, codexOn)
    if (nextTab !== activeTab) {
      setActiveTab(nextTab)
      setDetailKeyId(null)
      setDetailCredentialId(null)
      setDailyView(null)
      setFailureLogCredentialId(null)
      setThrottleLogCredentialId(null)
    }
  }, [codexOn, activeTab])
  // Codex 标签上的账号数：与 CodexAccountsPage 共用同一 queryKey 缓存，切页不重复请求
  const { data: codexAccountsData } = useCodexAccounts(codexOn)
  const { data: uiPreferences } = useUiPreferences()
  const { mutate: saveUiPreferences } = useUpdateUiPreferences()
  // 余额拉取逻辑群（缓存清理 / 首次拉取 / 返回刷新 / 切 tab 刷新 / 新增账号拉取 / 积分重算）
  const {
    balanceMap, failedBalanceIds, fetchBalance, finishBalanceBatch,
    verifyRun, syncCredentialsIfIdle,
    loadingBalanceIds, setLoadingBalanceIds,
    liveCreditsTotal, setLiveCreditsTotal,
    liveCreditsQueried, setLiveCreditsQueried,
    isFetchingBalances, prevEnabledIdsRef,
    refreshOnReturn,
  } = useBalanceFetcher({
    credentials: data?.credentials,
    refetch,
    queryClient,
    detailCredentialId,
    dailyView,
    activeTab,
  })
  // 浏览器标签页切回前台时自动刷新「账号管理」列表页（详情 / 日志子页、其他菜单页不触发）
  const onCredentialListView =
    activeTab === 'credentials' &&
    dailyView === null &&
    detailCredentialId === null &&
    failureLogCredentialId === null &&
    throttleLogCredentialId === null
  useReturnRefresh(onCredentialListView, refreshOnReturn)

  // 浏览器标签页 / 窗口切回前台或从侧边栏切回「使用日志」页时共用：
  // 保留用户此前选中的时间维度（今日 / 昨日 / 7 天 / 30 天 / 自定义），换 key 重新挂载使页码回到第 1 页并强制重拉最新数据
  const [dailyStatsRemountKey, setDailyStatsRemountKey] = useState(0)
  const resetDailyStatsView = () => {
    setActiveTab('credentials')
    setDetailKeyId(null)
    setDetailCredentialId(null)
    setDailyView('list')
    setDailyDetailFromSummary(false)
    queryClient.invalidateQueries({ queryKey: ['dailyUsage'] })
    queryClient.invalidateQueries({ queryKey: ['dailyUsageRecords'] })
    queryClient.invalidateQueries({ queryKey: ['usageRecordsByRange'] })
    queryClient.invalidateQueries({ queryKey: ['usageIps'] })
    setDailyStatsRemountKey((k) => k + 1)
  }
  useReturnRefresh(dailyView === 'list', resetDailyStatsView)

  const now = Date.now()
  const todayLocal = cstDateString(0, now)
  const yesterdayLocal = cstDateString(1, now)
  const todayStats = dailyUsageData?.find((d) => d.date === todayLocal) ?? null
  const yesterdayStats = dailyUsageData?.find((d) => d.date === yesterdayLocal) ?? null

  // ===== 指标条派生数据（仅用现有接口，缺数据一律降级为 null）=====
  const allCredentials = data?.credentials ?? []
  const selectedIds = useMemo(() => new Set(
    allCredentials.filter(c => rawSelectedIds.has(c.id)).map(c => c.id),
  ), [allCredentials, rawSelectedIds])
  // 关闭开关时不计 Codex：useCodexAccounts 停止后缓存数据仍会保留
  const codexAccountCount = codexOn ? (codexAccountsData?.accounts.length ?? 0) : 0
  // Kiro / Codex 切换 Tab：放进账号管理页头的面包屑行右侧，Kiro 与 Codex 两个分支共用
  const providerTabs = codexOn ? (
    <Segmented
      value={provider}
      onChange={setProvider}
      groupLabel={t('codex.providerTabs')}
      size="sm"
      options={[
        {
          key: 'kiro',
          label: 'Kiro',
          icon: <img src={`${import.meta.env.BASE_URL}logo-aurora-${theme}.svg`} alt="" className="size-[14px]" />,
          count: allCredentials.length,
        },
        { key: 'codex', label: 'Codex', icon: <CodexIcon className="size-[14px]" />, count: codexAccountCount },
      ]}
    />
  ) : undefined
  const nowMs = useNowTick()
  const previousTick = useRef(nowMs)
  useEffect(() => {
    const before = previousTick.current
    previousTick.current = nowMs
    if (data && crossedAccountExpiry(data.credentials, before, nowMs)) {
      syncCredentialsIfIdle()
    }
  }, [data, nowMs, syncCredentialsIfIdle])
  const stateFor = useCallback<AccountStateFor>(
    c => deriveAccountState(c, balanceMap.has(c.id), failedBalanceIds.has(c.id), nowMs),
    [balanceMap, failedBalanceIds, nowMs],
  )
  const abnormalCount = allCredentials.filter(c => accountStateGroup(stateFor(c)) === 'abnormal').length
  // 启用账号的剩余百分比：需已查到余额且 usageLimit > 0，否则跳过
  const enabledRemaining = allCredentials.flatMap(c => {
    if (c.disabled) return []
    const balance = balanceMap.get(c.id)
    if (!balance || balance.usageLimit <= 0) return []
    // 脏数据（remaining > usageLimit）会让文本显示 134% 而环形图封顶，这里统一裁剪
    const percent = Math.min(100, Math.max(0, (balance.remaining / balance.usageLimit) * 100))
    return [{ name: accountLabel(c), percent }]
  })
  const avgRemainingPercent = enabledRemaining.length > 0
    ? enabledRemaining.reduce((sum, item) => sum + item.percent, 0) / enabledRemaining.length
    : null
  // 日用量未加载时为 null（区别于「今天确实 0 次调用」）
  const todayRequests = dailyUsageData ? todayStats?.totalRequests ?? 0 : null
  const requestsDeltaPercent = todayRequests !== null && yesterdayStats && yesterdayStats.totalRequests > 0
    ? ((todayRequests - yesterdayStats.totalRequests) / yesterdayStats.totalRequests) * 100
    : null
  // 最近 7 天（日期升序），两条 sparkline 共用同一份切片
  const recent7 = (dailyUsageData ?? [])
    .slice()
    .sort((a, b) => a.date.localeCompare(b.date))
    .slice(-7)
  const requestTrend = recent7.map(d => d.totalRequests)
  // 今日 tokens：输入 + 输出合计；未加载为 null，已加载但无当日记录为 0
  const todayInputTokens = dailyUsageData ? todayStats?.totalInputTokens ?? 0 : null
  const todayOutputTokens = dailyUsageData ? todayStats?.totalOutputTokens ?? 0 : null
  const todayTokens =
    todayInputTokens === null || todayOutputTokens === null
      ? null
      : todayInputTokens + todayOutputTokens
  // 今日 credits 消耗：口径与 todayRequests 一致（未加载为 null，已加载但无当日记录为 0）
  const todayCredits = dailyUsageData ? todayStats?.totalCredits ?? 0 : null
  // credits 是浮点量，分母仅守 > 0 会让极小基线（如 0.001）放大出无意义的百分比；抬到 0.5 起算
  const creditsDeltaPercent = todayCredits !== null && yesterdayStats && yesterdayStats.totalCredits >= CREDITS_DELTA_MIN_BASE
    ? ((todayCredits - yesterdayStats.totalCredits) / yesterdayStats.totalCredits) * 100
    : null
  // 今日缓存命中率：口径 = cacheRead / input（后端 input 已含 cache 命中部分）；无记录或 input 为 0 时不展示
  const todayCacheRatePercent = dailyUsageData && todayStats
    && Number.isFinite(todayStats.totalInputTokens) && todayStats.totalInputTokens > 0
    && Number.isFinite(todayStats.totalCacheReadTokens)
    ? (todayStats.totalCacheReadTokens / todayStats.totalInputTokens) * 100
    : null
  const creditsTrend = recent7.map(d => d.totalCredits)
  // 后端无按天失败数，只能给账号池累计值
  const cumulativeFailures = allCredentials.reduce((sum, c) => sum + c.failureCount, 0)
  const cumulativeAttempts = allCredentials.reduce((sum, c) => sum + c.successCount + c.failureCount, 0)
  const cumulativeFailureRate = cumulativeAttempts > 0 ? (cumulativeFailures / cumulativeAttempts) * 100 : null

  // 过滤条件生命周期随 Dashboard 会话延长（切 tab 不再卸载重置），删除 API Key / 账号后
  // 选中 ID 会残留：查询恒空、下拉只剩 #N 兜底标签。列表尚未加载（undefined）时不判定，
  // 避免首次渲染把有效选择误清；已加载的空列表仍需复位（删光最后一项后同样要清掉残留 ID）。
  useEffect(() => {
    if (dailyApiKeyId === null || apiKeys === undefined) return
    if (!apiKeys.some((k) => k.id === dailyApiKeyId)) setDailyApiKeyId(null)
  }, [apiKeys, dailyApiKeyId])
  useEffect(() => {
    const credentials = data?.credentials
    if (dailyCredentialId === null || dailyCredentialId < 0 || credentials === undefined) return
    if (!credentials.some((c) => c.id === dailyCredentialId)) setDailyCredentialId(null)
  }, [data?.credentials, dailyCredentialId])

  // ===== 搜索 / 筛选 / 分页派生管道（排序状态在 T15 接表头时接入 sortCredentials）=====
  // 搜索：昵称 / 邮箱 / 账号 ID，不区分大小写
  const filtered = useMemo(() => {
    const q = searchQuery.trim().toLowerCase()
    if (!q) return allCredentials
    return allCredentials.filter(
      c =>
        (c.nickname ?? '').toLowerCase().includes(q) ||
        (c.email ?? '').toLowerCase().includes(q) ||
        String(c.id).includes(q),
    )
  }, [allCredentials, searchQuery])
  // 分段计数与筛选、指标条共用状态分组。
  const stateCounts = useMemo(() => {
    const counts: Record<AccountStatusFilter, number> = {
      all: filtered.length,
      healthy: 0,
      abnormal: 0,
      disabled: 0,
      quota_exceeded: 0,
      quota_limit_reached: 0,
      pending: 0,
    }
    filtered.forEach(c => {
      counts[accountStateGroup(stateFor(c))] += 1
    })
    return counts
  }, [filtered, stateFor])
  const visible = useMemo(() => {
    if (statusFilter === 'all') return filtered
    return filtered.filter(c => accountStateGroup(stateFor(c)) === statusFilter)
  }, [filtered, statusFilter, stateFor])
  // 排序键快照（T15 CR Medium ②）：按「剩余额度」排序时批量查询余额，每个结果到达都会改变
  // 排序键，实时重排会让行位置持续跳动。改为只在查询静止时刷新快照 —— 查询期间维持既有顺序，
  // 全部返回后一次性重排
  const [remainingSnapshot, setRemainingSnapshot] = useState<Map<number, number>>(new Map())
  useEffect(() => {
    if (loadingBalanceIds.size > 0) return
    setRemainingSnapshot(new Map([...balanceMap].map(([id, b]) => [id, b.remaining])))
  }, [loadingBalanceIds, balanceMap])
  // 排序（design.md 决策 4）：sortKey 为 null 时保持后端返回顺序，与设计稿默认中性排序态一致
  const sorted = useMemo(
    () =>
      sortKey
        ? sortCredentials(visible, sortKey, sortDir, id => remainingSnapshot.get(id) ?? null)
        : visible,
    [visible, sortKey, sortDir, remainingSnapshot],
  )
  const totalPages = Math.max(1, Math.ceil(sorted.length / itemsPerPage))
  // 可见集合会随余额查询实时收缩（pending → healthy），页码在渲染期钳制，
  // 不依赖重置 effect 的异步时序，避免停留在越界的空白页且分页控件被隐藏
  const page = Math.min(currentPage, totalPages)
  const startIndex = (page - 1) * itemsPerPage
  const paged = sorted.slice(startIndex, startIndex + itemsPerPage)
  // 全选只作用于当前页；跨页已选项保留，汇总在页脚（T18）
  const allPagedSelected = paged.length > 0 && paged.every(c => selectedIds.has(c.id))
  const somePagedSelected = !allPagedSelected && paged.some(c => selectedIds.has(c.id))
  const isFiltered = searchQuery.trim() !== '' || statusFilter !== 'all'

  const disabledCredentialCount = data?.credentials.filter(credential => credential.disabled).length || 0

  // 凭据列表 / 搜索词 / 状态筛选任一变化时回到第一页（排序变化的重置在 handleSort 内）
  useEffect(() => {
    setCurrentPage(1)
  }, [data?.credentials.length, searchQuery, statusFilter])

  // 账号列表加载后触发模型数批量刷新：仅刷新缓存缺失/过期的账号（后端 30 分钟 TTL），
  // 完成后 invalidate 列表让昵称右侧的模型数徽标自动补全。
  // 触发签名 = 账号集合 + 缺失集合：后端为 stale-while-revalidate，仅服务进程重启
  // （进程内缓存清空）会整批带出空值；仅比较账号集合会漏掉这种变化，徽标缺席到整页刷新。
  // 基线随列表快照无条件跟进：补全后再次整批变空时仍能与旧快照区分，不会漏补刷。
  // 补全瞬间会再空刷新一次（后端全新鲜时直接返回 0/0），之后无变化即停；
  // 上游持续失败不改变缺失集合，不会形成请求循环。
  const lastRefreshTriggerRef = useRef({ ids: '', missing: '' })
  const credentialIds = useMemo(
    () => (data?.credentials ?? []).map(c => c.id).join(','),
    [data?.credentials],
  )
  const missingModelCountKey = useMemo(
    () =>
      (data?.credentials ?? [])
        .filter(c => !c.disabled && c.modelCount == null)
        .map(c => c.id)
        .join(','),
    [data?.credentials],
  )
  useEffect(() => {
    if (!credentialIds) return
    const last = lastRefreshTriggerRef.current
    const idsChanged = last.ids !== credentialIds
    const missingChanged = missingModelCountKey !== last.missing
    // ref 无条件跟进当前快照：即使本次不触发，也要记住「已同步过这个缺失集合」，
    // 否则补全后再次整批变空时会因与旧 ref 相同而被永久跳过
    lastRefreshTriggerRef.current = { ids: credentialIds, missing: missingModelCountKey }
    if (!idsChanged && !missingChanged) return
    refreshModelCounts()
  }, [credentialIds, missingModelCountKey, refreshModelCounts])

  const handleViewBalance = (id: number) => {
    setSelectedCredentialId(id)
    setBalanceDialogOpen(true)
  }

  // 单账号重查余额（行内「更多 → 重新查询余额」）：与批量查询共用 loadingBalanceIds / balanceMap，
  // 写回 balanceMap 后由既有 effect 自动重算全局积分与排序快照
  const handleRefetchBalance = async (id: number) => {
    // 防重入用 ref：state 在同一事件循环内读到的是渲染期快照，挡不住连点
    if (refetchingBalanceIds.current.has(id)) return
    refetchingBalanceIds.current.add(id)
    setLoadingBalanceIds(prev => new Set(prev).add(id))
    try {
      await fetchBalance(id)
      if (data?.credentials.some(c => c.id === id && c.disabled)) handleViewBalance(id)
    } catch (error) {
      toast.error(t('credentials.toastOpFailed', { message: extractErrorMessage(error) }))
    } finally {
      refetchingBalanceIds.current.delete(id)
      setLoadingBalanceIds(prev => {
        const next = new Set(prev)
        next.delete(id)
        return next
      })
    }
  }

  const handleLogout = () => {
    statusBatch.current = null
    storage.removeApiKey()
    queryClient.clear()
    onLogout()
  }

  // 侧栏「退出登录」按钮：二次确认，避免误点丢失当前管理会话；
  // 数据加载失败页的「重新登录」按钮仍走 handleLogout 直接退出
  const handleLogoutWithConfirm = async () => {
    if (!(await confirmDialog(t('common.confirmLogout')))) return
    handleLogout()
  }

  const sidebarCollapsedRef = useRef(sidebarCollapsed)
  sidebarCollapsedRef.current = sidebarCollapsed

  const toggleSidebarCollapsed = () => {
    const prev = sidebarCollapsed
    const next = !prev
    setSidebarCollapsed(next)
    writeStoredSidebarCollapsed(next)
    saveUiPreferences(
      { adminSidebarCollapsed: next },
      {
        onError: (err) => {
          setSidebarCollapsed(prev)
          writeStoredSidebarCollapsed(prev)
          toast.error(t('credentials.toastOpFailed', { message: extractErrorMessage(err) }))
        },
      },
    )
  }

  // 同步服务端持久化的主侧边栏状态（跨设备访问保持一致）
  useEffect(() => {
    if (!uiPreferences) return
    writeStoredSidebarCollapsed(uiPreferences.adminSidebarCollapsed)
    if (sidebarCollapsedRef.current !== uiPreferences.adminSidebarCollapsed) {
      setSidebarCollapsed(uiPreferences.adminSidebarCollapsed)
    }
  }, [uiPreferences?.adminSidebarCollapsed])

  // 选择管理
  const toggleSelect = (id: number) => {
    const newSelected = new Set(selectedIds)
    if (newSelected.has(id)) {
      statusBatch.current?.delete(id)
      newSelected.delete(id)
    } else {
      newSelected.add(id)
    }
    setSelectedIds(newSelected)
  }

  const deselectAll = () => {
    statusBatch.current?.clear()
    setSelectedIds(new Set())
  }

  // 批量导出选中的账号（与导出弹窗共用同一端点）
  const handleBatchExport = () => {
    if (selectedIds.size === 0) return
    const count = selectedIds.size
    void exportCredentials(Array.from(selectedIds))
      .then(() => toast.success(t('credentials.toastExportSuccess', { count })))
      .catch(error =>
        toast.error(t('credentials.toastExportFailed', { message: extractErrorMessage(error) })),
      )
  }

  const toggleSelectPage = () => {
    const next = new Set(selectedIds)
    if (allPagedSelected) paged.forEach(c => statusBatch.current?.delete(c.id))
    paged.forEach(c => (allPagedSelected ? next.delete(c.id) : next.add(c.id)))
    setSelectedIds(next)
  }

  // 同列再点切换升降序，换列一律从升序开始；第三次点击（同列同向再点）回到默认排序；
  // 排序改变后回到第一页；每次变化同步持久化到 localStorage
  const handleSort = (key: AccountSortKey) => {
    // 持久化失败（如配额耗尽）不应中断内存中的排序与页码重置
    try {
      if (sortKey === key && sortDir === 'desc') {
        // 同列已两次点击（asc→desc），再点恢复默认排序
        setSortKey(null)
        setSortDir('asc')
        localStorage.removeItem(ACCOUNT_SORT_STORAGE_KEY)
        localStorage.removeItem(ACCOUNT_SORT_STORAGE_KEY_DIR)
      } else if (sortKey === key) {
        setSortDir('desc')
        localStorage.setItem(ACCOUNT_SORT_STORAGE_KEY_DIR, 'desc')
      } else {
        setSortKey(key)
        setSortDir('asc')
        localStorage.setItem(ACCOUNT_SORT_STORAGE_KEY, key)
        localStorage.removeItem(ACCOUNT_SORT_STORAGE_KEY_DIR)
      }
    } catch (error) {
      console.warn('账号排序偏好保存失败', error)
    }
    setCurrentPage(1)
  }

  const clearFilters = () => {
    setSearchQuery('')
    setStatusFilter('all')
  }

  const handleBatchDisabled = async (ids: number[], disabled: boolean) => {
    const count = ids.length
    const session = storage.getApiKey()
    if (!count || !session || batchBusy) return
    const pending = new Set(ids)
    statusBatch.current = pending
    const isCurrent = () => statusBatch.current === pending && storage.getApiKey() === session
    const prompt = disabled ? 'dashboard.confirmBatchDisable' : 'dashboard.confirmBatchEnable'
    try {
      if (!(await confirmDialog(t(prompt, { count }))) || !isCurrent()) return
      setBatchBusy(true)
      const result = await batchSetDisabled(ids, disabled, setBatchCredentialDisabled, isCurrent)
      if (!result || !isCurrent()) return
      await queryClient.invalidateQueries({ queryKey: ['credentials'] })
      if (!isCurrent()) return
      const { failed, skipped } = result
      const success = count - skipped - failed.size
      setSelectedIds(current => remainingSelection(current, pending, failed))
      if (failed.size) {
        toast.warning(t('dashboard.toastBatchStatusFailed', {
          success, skipped,
          fail: failed.size,
          message: extractErrorMessage(failed.values().next().value),
        }))
      } else if (skipped) {
        toast.success(t('dashboard.toastBatchStatusSkipped', { success, skipped }))
      } else {
        toast.success(t(disabled ? 'dashboard.toastBatchDisabled' : 'dashboard.toastBatchEnabled', { count }))
      }
    } finally {
      if (statusBatch.current === pending) {
        statusBatch.current = null
        setBatchBusy(false)
      }
    }
  }

  // 批量删除
  const handleBatchDelete = async () => {
    if (selectedIds.size === 0) {
      toast.error(t('dashboard.toastSelectToDelete'))
      return
    }

    const ids = Array.from(selectedIds)

    if (!(await confirmDialog(t('dashboard.confirmDeleteSelected', { count: ids.length })))) {
      return
    }

    setBatchBusy(true)
    let successCount = 0
    let failCount = 0

    for (const id of ids) {
      try {
        await new Promise<void>((resolve, reject) => {
          deleteCredential(id, {
            onSuccess: () => {
              successCount++
              resolve()
            },
            onError: (err) => {
              failCount++
              reject(err)
            }
          })
        })
      } catch (error) {
        // 错误已在 onError 中处理
      }
    }

    if (failCount === 0) {
      toast.success(t('dashboard.toastDeleteSuccess', { count: successCount }))
    } else {
      toast.warning(t('dashboard.toastDeletePartial', { success: successCount, fail: failCount }))
    }

    setBatchBusy(false)
    deselectAll()
  }

  // 批量恢复异常
  const handleBatchResetFailure = async () => {
    if (selectedIds.size === 0) {
      toast.error(t('dashboard.toastSelectToRestore'))
      return
    }

    const failedIds = Array.from(selectedIds).filter(id => {
      const cred = data?.credentials.find(c => c.id === id)
      return cred && cred.failureCount > 0
    })

    if (failedIds.length === 0) {
      toast.error(t('dashboard.toastNoFailedSelected'))
      return
    }

    setBatchBusy(true)
    let successCount = 0
    let failCount = 0

    for (const id of failedIds) {
      try {
        await new Promise<void>((resolve, reject) => {
          resetFailure(id, {
            onSuccess: () => {
              successCount++
              resolve()
            },
            onError: (err) => {
              failCount++
              reject(err)
            }
          })
        })
      } catch (error) {
        // 错误已在 onError 中处理
      }
    }

    if (failCount === 0) {
      toast.success(t('dashboard.toastRestoreSuccess', { count: successCount }))
    } else {
      toast.warning(t('dashboard.toastRestorePartial', { success: successCount, fail: failCount }))
    }

    setBatchBusy(false)
    deselectAll()
  }

  // 刷新（逐个查询余额，避免瞬时并发）；兼具原独立刷新按钮的职责：
  // 重拉账号运行时快照（失败计数/健康状态/自动禁用等）
  const handleQueryCurrentPageInfo = async () => {
    // 与切 tab 刷新口径对齐：同步失效每日统计（今日消耗积分/请求数/缓存命中率等）
    queryClient.invalidateQueries({ queryKey: ['dailyUsage'] })
    const allCredentials = data?.credentials || []

    const ids = allCredentials
      .filter(credential => !credential.disabled)
      .map(credential => credential.id)

    if (ids.length === 0) {
      void refetch()
      toast.error(t(allCredentials.length ? 'dashboard.toastNoQueryableEnabled' : 'dashboard.toastNoQueryable'))
      return
    }

    setQueryingInfo(true)
    isFetchingBalances.current = true
    setQueryInfoProgress({ current: 0, total: ids.length })
    setLiveCreditsTotal(null)
    setLiveCreditsQueried(0)

    let successCount = 0
    let failCount = 0
    let runningTotal = 0
    let runningLimit = 0

    for (let i = 0; i < ids.length; i++) {
      const id = ids[i]

      setLoadingBalanceIds(prev => {
        const next = new Set(prev)
        next.add(id)
        return next
      })

      try {
        const balance = await fetchBalance(id)
        successCount++
        runningTotal += balance.remaining
        runningLimit += balance.usageLimit

        setLiveCreditsTotal({ remaining: runningTotal, usageLimit: runningLimit })
        setLiveCreditsQueried(i + 1)
      } catch (error) {
        failCount++
        setLiveCreditsQueried(i + 1)
      } finally {
        setLoadingBalanceIds(prev => {
          const next = new Set(prev)
          next.delete(id)
          return next
        })
      }

      setQueryInfoProgress({ current: i + 1, total: ids.length })
    }

    setQueryingInfo(false)
    finishBalanceBatch()
    prevEnabledIdsRef.current = new Set(ids)

    if (failCount === 0) {
      toast.success(t('dashboard.toastQueryDone', { success: successCount, total: ids.length }))
    } else {
      toast.warning(t('dashboard.toastQueryPartial', { success: successCount, fail: failCount }))
    }
  }

  // 批量验活
  const finishVerify = () => {
    verifyRun.current = null
    setVerifying(false)
    syncCredentialsIfIdle()
  }

  const handleBatchVerify = async () => {
    if (verifyRun.current) {
      setVerifyDialogOpen(true)
      return
    }
    if (selectedIds.size === 0) {
      toast.error(t('dashboard.toastSelectToVerify'))
      return
    }

    // 初始化状态
    setVerifying(true)
    const run = Symbol()
    verifyRun.current = run
    const ids = Array.from(selectedIds)
    setVerifyProgress({ current: 0, total: ids.length })

    // 初始化结果，所有凭据状态为 pending
    const initialResults = new Map<number, VerifyResult>()
    ids.forEach(id => {
      initialResults.set(id, { id, status: 'pending' })
    })
    setVerifyResults(initialResults)
    setVerifyDialogOpen(true)

    try {
      const success = await verifySelected(ids, run)
      if (verifyRun.current === run) {
        toast.success(t('dashboard.toastVerifyDone', { success, total: ids.length }))
      }
    } finally {
      if (verifyRun.current === run) finishVerify()
    }
  }

  const verifySelected = async (ids: number[], run: symbol) => {
    let successCount = 0
    for (let i = 0; i < ids.length; i++) {
      if (verifyRun.current !== run) break

      const id = ids[i]

      // 更新当前凭据状态为 verifying
      setVerifyResults(prev => {
        const newResults = new Map(prev)
        newResults.set(id, { id, status: 'verifying' })
        return newResults
      })

      try {
        const balance = await fetchBalance(id)
        if (verifyRun.current !== run) break
        successCount++

        // 更新为成功状态
        setVerifyResults(prev => {
          const newResults = new Map(prev)
          newResults.set(id, {
            id,
            status: 'success',
            usage: `${balance.currentUsage}/${balance.usageLimit}`
          })
          return newResults
        })
      } catch (error) {
        if (verifyRun.current !== run) break
        // 更新为失败状态
        setVerifyResults(prev => {
          const newResults = new Map(prev)
          newResults.set(id, {
            id,
            status: 'failed',
            error: extractErrorMessage(error)
          })
          return newResults
        })
      }

      // 更新进度
      setVerifyProgress({ current: i + 1, total: ids.length })

      // 添加延迟防止封号（最后一个不需要延迟）
      if (i < ids.length - 1) {
        await new Promise(resolve => setTimeout(resolve, 2000))
      }
    }
    return successCount
  }

  // 取消验活
  const handleCancelVerify = () => {
    finishVerify()
    toast.info(t('dashboard.toastVerifyCancelled'))
  }

  // 切换负载均衡模式
  if (isLoading) {
    return (
      <div className="min-h-screen flex items-center justify-center bg-app-canvas">
        <div className="text-center">
          <div className="animate-spin rounded-full h-12 w-12 border-b-2 border-primary mx-auto mb-4"></div>
          <p className="text-muted-foreground">{t('common.loading')}</p>
        </div>
      </div>
    )
  }

  if (error) {
    return (
      <div className="min-h-screen flex items-center justify-center bg-app-canvas p-4">
        <Card className="w-full max-w-md">
          <CardContent className="pt-6 text-center">
            <div className="text-danger mb-4">{t('common.loadFailed')}</div>
            <p className="text-muted-foreground mb-4">{(error as Error).message}</p>
            <div className="space-x-2">
              <Button onClick={() => refetch()}>{t('common.retry')}</Button>
              <Button variant="outline" onClick={handleLogout}>{t('common.relogin')}</Button>
            </div>
          </CardContent>
        </Card>
      </div>
    )
  }

  const navGroups = [
    {
      title: t('dashboard.navMain'),
      items: buildMainNavItems({
        credentials: { key: 'credentials', label: t('dashboard.navCredentials'), icon: Server, count: data && allCredentials.length + codexAccountCount > 0 ? allCredentials.length + codexAccountCount : undefined, active: activeTab === 'credentials' && dailyView === null, onClick: () => { setActiveTab('credentials'); setDetailKeyId(null); setDetailCredentialId(null); setDailyView(null) } },
        apiKeys: { key: 'apikeys', label: 'API Keys', icon: Key, count: apiKeys && apiKeys.length > 0 ? apiKeys.length : undefined, active: activeTab === 'apikeys', onClick: () => { setActiveTab('apikeys'); setDetailKeyId(null); setDetailCredentialId(null); setDailyView(null) } },
        daily: { key: 'daily', label: t('dashboard.navDailyStats'), icon: BarChart2, count: undefined, active: dailyView !== null, onClick: () => { resetDailyStatsView(); setDailyFromSidebar(true) } },
        models: { key: 'models', label: t('dashboard.navModels'), icon: Boxes, count: undefined, active: activeTab === 'models', onClick: () => { setActiveTab('models'); setDetailKeyId(null); setDetailCredentialId(null); setDailyView(null) } },
        chat: { key: 'chat', label: t('dashboard.navChat'), icon: MessageSquare, count: undefined, active: activeTab === 'chat', onClick: () => { setActiveTab('chat'); setDetailKeyId(null); setDetailCredentialId(null); setDailyView(null) } },
        imageGenLabel: t('dashboard.navImageGen'),
        imageGenIcon: ImageIcon,
        codexEnabled: codexOn,
        activeTab,
        onSelectImageGen: () => {
          setActiveTab('imagegen')
          setDetailKeyId(null)
          setDetailCredentialId(null)
          setDailyView(null)
          setFailureLogCredentialId(null)
          setThrottleLogCredentialId(null)
          setMobileNavOpen(false)
        },
      }),
    },
    {
      title: t('dashboard.navSystem'),
      items: [
        { key: 'logs', label: t('dashboard.navLogs'), icon: ScrollText, count: undefined, active: activeTab === 'logs', onClick: () => { setActiveTab('logs'); setDetailKeyId(null); setDetailCredentialId(null); setDailyView(null) } },
        { key: 'theme', label: t('dashboard.navTheme'), icon: Palette, count: undefined, active: activeTab === 'theme', onClick: () => { setActiveTab('theme'); setDetailKeyId(null); setDetailCredentialId(null); setDailyView(null) } },
        { key: 'settings', label: t('dashboard.navSettings'), icon: Settings, count: undefined, active: activeTab === 'settings' || activeTab === 'prompts', onClick: () => { setActiveTab('settings'); setDetailKeyId(null); setDetailCredentialId(null); setDailyView(null) } },
      ],
    },
  ]


  return (
    <div className="flex min-h-screen bg-app-canvas">
      {/* 移动端固定顶栏（仅 <768px 显示，桌面端隐藏） */}
      <header className="fixed inset-x-0 top-0 z-20 flex h-12 items-center justify-between border-b-[0.5px] border-hairline bg-sidebar-canvas px-3.5 md:hidden">
        <div className="flex min-w-0 items-center gap-2.5">
          <Button
            variant="ghost"
            size="icon"
            className="h-8 w-8 shrink-0 text-ink-2 hover:bg-surface-3 hover:text-ink"
            onClick={() => setMobileNavOpen(true)}
            aria-label={t('dashboard.expandSidebar')}
            aria-expanded={mobileNavOpen}
            aria-controls="admin-sidebar"
          >
            <Menu className="h-4 w-4" />
          </Button>
          <img
            src={`${import.meta.env.BASE_URL}logo-aurora-dark.svg`}
            alt="Kiro2CCProxy"
            className="hidden h-6 w-6 shrink-0 rounded-[6px] shadow-hair dark:block"
          />
          <img
            src={`${import.meta.env.BASE_URL}logo-aurora-light.svg`}
            alt="Kiro2CCProxy"
            className="h-6 w-6 shrink-0 rounded-[6px] shadow-hair dark:hidden"
          />
          <span className="truncate text-[13.5px] font-semibold tracking-[-.01em]">Kiro2CCProxy</span>
        </div>
      </header>

      {/* 左侧 Sidebar（自本文件拆出，纯代码搬移） */}
      <Sidebar
        sidebarCollapsed={sidebarCollapsed}
        isDesktop={isDesktop}
        navGroups={navGroups}
        serverInfo={serverInfo}
        serverInfoError={!!serverInfoError}
        theme={theme}
        toggleSidebarCollapsed={toggleSidebarCollapsed}
        handleLogout={handleLogoutWithConfirm}
        toggleTheme={toggleTheme}
        mobileOpen={mobileNavOpen}
        onMobileClose={() => setMobileNavOpen(false)}
      />

      {/* 主内容 */}
      <main className={`${sidebarCollapsed ? 'ml-16' : 'ml-[208px]'} max-md:ml-0 flex-1 min-w-0 min-h-screen px-9 py-7 max-md:px-3.5 max-md:pt-[62px] max-md:pb-5 transition-[margin-left] ${SIDEBAR_MOTION_BASE}`}>
        {activeTab === 'logs' ? (
          <LogViewerPage />
        ) : activeTab === 'docs' ? (
          <DocsPage onBack={() => setActiveTab('credentials')} />
        ) : activeTab === 'theme' ? (
          <ThemeSettingsPage />
        ) : activeTab === 'prompts' ? (
          <SystemPromptsPage onBack={() => setActiveTab('settings')} />
        ) : activeTab === 'settings' ? (
          <SettingsPanel
            onOpenPrompts={() => setActiveTab('prompts')}
            onOpenThemeSettings={() => {
              setActiveTab('theme')
              setDetailKeyId(null)
              setDetailCredentialId(null)
              setDailyView(null)
            }}
            onOpenChangelog={() => {
              setActiveTab('changelog')
              setDetailKeyId(null)
              setDetailCredentialId(null)
              setDailyView(null)
            }}
          />
        ) : activeTab === 'models' ? (
          <ModelListPage initialProvider={provider} />
        ) : activeTab === 'chat' ? (
          <PlaygroundPage />
        ) : activeTab === 'changelog' ? (
          <ChangelogPage onBack={() => setActiveTab('settings')} />
        ) : activeTab === 'apikeys' ? (
          detailKeyId !== null ? (
            <ApiKeyDetailPage
              keyId={detailKeyId}
              onBack={() => setDetailKeyId(null)}
            />
          ) : (
            <ApiKeysPanel onViewDetail={(key: ApiKeyItem) => setDetailKeyId(key.id)} />
          )
        ) : activeTab === 'imagegen' && codexOn ? (
          <ImageStudioPage />
        ) : dailyView === 'list' ? (
          <DailyStatsPage
            key={dailyStatsRemountKey}
            showBack={!dailyFromSidebar}
            onBack={() => setDailyView(null)}
            onOpenSummary={() => setDailyView('summary')}
            range={dailyRange}
            onRangeChange={setDailyRange}
            customRange={dailyCustomRange}
            onCustomRangeChange={setDailyCustomRange}
            apiKeyId={dailyApiKeyId}
            onApiKeyChange={setDailyApiKeyId}
            credentialId={dailyCredentialId}
            onCredentialChange={setDailyCredentialId}
            source={dailySource}
            onSourceChange={setDailySource}
            model={dailyModel}
            onModelChange={setDailyModel}
            ip={dailyIp}
            onIpChange={setDailyIp}
          />
        ) : dailyView === 'summary' ? (
          <DailySummaryPage
            source={dailySource}
            onBack={() => setDailyView('list')}
            onViewDay={(date) => {
              setDailyDetailFromSummary(true)
              setDailyView(date)
            }}
            sumRange={dailySummaryRange}
            onSumRangeChange={setDailySummaryRange}
            customRange={dailySummaryCustomRange}
            onCustomRangeChange={setDailySummaryCustomRange}
          />
        ) : dailyView !== null ? (
          <DailyDetailPage
            date={dailyView}
            onBack={() => {
              setDailyView(dailyDetailFromSummary ? 'summary' : 'list')
              setDailyDetailFromSummary(false)
            }}
            source={dailySource}
          />
        ) : failureLogCredentialId !== null ? (
          <FailureLogPage
            credentialId={failureLogCredentialId}
            onBack={() => setFailureLogCredentialId(null)}
          />
        ) : throttleLogCredentialId !== null ? (
          <ThrottleLogPage
            credentialId={throttleLogCredentialId}
            onBack={() => setThrottleLogCredentialId(null)}
          />
        ) : detailCredentialId !== null ? (
          <CredentialDetailPage
            stateFor={stateFor}
            credentialId={detailCredentialId}
            onBack={() => setDetailCredentialId(null)}
          />
        ) : (
        /* 整页撑满视口的 flex 列：页头/指标条/工具栏自然高度，凭据列表面板吃满剩余空间并在内部滚动。
           56px 补偿 <main> 的 py-7（28px × 2），与使用日志页同口径 */
        <div className="flex h-[calc(100vh-56px)] min-h-[480px] flex-col">
        {codexOn && provider === 'codex' ? (
          <CodexAccountsPage
            crumbExtra={providerTabs}
            onOpenDocs={() => { setActiveTab('docs'); setDetailKeyId(null); setDetailCredentialId(null); setDailyView(null) }}
          />
        ) : (
        <>
        {/* 页头 + 指标条（自本文件拆出，纯代码搬移） */}
        <DashboardHeadMetrics
          crumbExtra={providerTabs}
          total={data?.total ?? 0}
          enabledCount={allCredentials.length - disabledCredentialCount}
          disabledCredentialCount={disabledCredentialCount}
          abnormalCount={abnormalCount}
          creditsTotal={liveCreditsTotal?.remaining ?? null}
          creditsLimit={liveCreditsTotal?.usageLimit ?? null}
          creditsQueried={liveCreditsQueried}
          avgRemainingPercent={avgRemainingPercent}
          todayRequests={todayRequests}
          requestsDeltaPercent={requestsDeltaPercent}
          requestTrend={requestTrend}
          todayTokens={todayTokens}
          todayInputTokens={todayInputTokens}
          todayOutputTokens={todayOutputTokens}
          todayCredits={todayCredits}
          todayCacheRatePercent={todayCacheRatePercent}
          creditsDeltaPercent={creditsDeltaPercent}
          creditsTrend={creditsTrend}
          cumulativeFailures={cumulativeFailures}
          cumulativeFailureRate={cumulativeFailureRate}
          onTodayClick={() => {
            setDailyView('list')
            setDailyFromSidebar(false)
            setDailyRange('today')
            setDailyCustomRange(null)
            // 卡片数值取自 Kiro-only 日用量，落地页须按 Kiro 来源并清空其余过滤才与卡片一致
            setDailyApiKeyId(null)
            setDailyCredentialId(null)
            setDailySource('kiro')
            setDailyModel(null)
            setDailyIp(null)
            setDailyDetailFromSummary(false)
          }}
          onOpenDocs={() => { setActiveTab('docs'); setDetailKeyId(null); setDetailCredentialId(null); setDailyView(null) }}
        />

        {/* 凭据列表（自本文件拆出，纯代码搬移） */}
        <CredentialList
          stateFor={stateFor}
          allCredentials={allCredentials}
          handleQueryCurrentPageInfo={handleQueryCurrentPageInfo}
          queryingInfo={queryingInfo}
          queryInfoProgress={queryInfoProgress}
          openBatchImport={() => setBatchImportDialogOpen(true)}
          openExportDialog={() => setExportDialogOpen(true)}
          verifying={verifying}
          verifyDialogOpen={verifyDialogOpen}
          openVerifyDialog={() => setVerifyDialogOpen(true)}
          verifyProgress={verifyProgress}
          openKiroLoginChoice={() => setKiroLoginChoiceOpen(true)}
          searchQuery={searchQuery}
          onSearchChange={setSearchQuery}
          statusFilter={statusFilter}
          onStatusFilterChange={setStatusFilter}
          counts={stateCounts}
          dataUpdatedAt={dataUpdatedAt}
          paged={paged}
          sorted={sorted}
          allPagedSelected={allPagedSelected}
          somePagedSelected={somePagedSelected}
          toggleSelectPage={toggleSelectPage}
          sortKey={sortKey}
          sortDir={sortDir}
          handleSort={handleSort}
          isFiltered={isFiltered}
          clearFilters={clearFilters}
          selectedIds={selectedIds}
          batchBusy={batchBusy}
          handleBatchDisabled={handleBatchDisabled}
          handleBatchVerify={handleBatchVerify}
          handleBatchResetFailure={handleBatchResetFailure}
          handleBatchDelete={handleBatchDelete}
          handleBatchExport={handleBatchExport}
          deselectAll={deselectAll}
          page={page}
          totalPages={totalPages}
          itemsPerPage={itemsPerPage}
          setCurrentPage={setCurrentPage}
          balanceMap={balanceMap}
          loadingBalanceIds={loadingBalanceIds}
          rpmByCredential={rpmData?.byCredential}
          toggleSelect={toggleSelect}
          setFailureLogCredentialId={setFailureLogCredentialId}
          setThrottleLogCredentialId={setThrottleLogCredentialId}
          onViewModels={(id) => {
            setModelsCredentialId(id)
            setModelsDialogOpen(true)
          }}
          onTestConnection={setTestConnectionCredentialId}
          onViewUsage={setUsageCredentialId}
          handleViewBalance={handleViewBalance}
          setDetailCredentialId={setDetailCredentialId}
          handleRefetchBalance={handleRefetchBalance}
        />
        </>
        )}
        </div>
        )}
      </main>

      {/* 对话框群（自本文件拆出，纯代码搬移） */}
      <DashboardDialogs
        stateFor={stateFor}
        selectedCredentialId={selectedCredentialId}
        selectedCredential={
          data?.credentials.find((c) => c.id === selectedCredentialId) ?? null
        }
        balanceDialogOpen={balanceDialogOpen}
        setBalanceDialogOpen={setBalanceDialogOpen}
        modelsCredentialId={modelsCredentialId}
        modelsDialogOpen={modelsDialogOpen}
        setModelsDialogOpen={setModelsDialogOpen}
        kiroSocialDialogOpen={kiroSocialDialogOpen}
        setKiroSocialDialogOpen={setKiroSocialDialogOpen}
        kiroDeviceDialogOpen={kiroDeviceDialogOpen}
        setKiroDeviceDialogOpen={setKiroDeviceDialogOpen}
        kiroLoginChoiceOpen={kiroLoginChoiceOpen}
        setKiroLoginChoiceOpen={setKiroLoginChoiceOpen}
        batchImportDialogOpen={batchImportDialogOpen}
        setBatchImportDialogOpen={setBatchImportDialogOpen}
        exportDialogOpen={exportDialogOpen}
        setExportDialogOpen={setExportDialogOpen}
        credentials={allCredentials}
        verifyDialogOpen={verifyDialogOpen}
        setVerifyDialogOpen={setVerifyDialogOpen}
        verifying={verifying}
        verifyProgress={verifyProgress}
        verifyResults={verifyResults}
        handleCancelVerify={handleCancelVerify}
      />

      {/* 测试连接：只发往被点账号，流式展示上游输出与耗时 */}
      <TestConnectionDialog
        // 弹窗常驻不卸载，按账号换 key 让状态（模型 / 输出 / 结果）随账号隔离
        key={testConnectionCredentialId ?? 'closed'}
        credentialId={testConnectionCredentialId}
        open={testConnectionCredentialId !== null}
        onOpenChange={(open) => {
          if (!open) setTestConnectionCredentialId(null)
        }}
      />

      {/* 使用详情：按账号换 key 让 Tab / 范围等状态随账号隔离 */}
      <AccountUsageDialog
        key={usageCredentialId ?? 'closed'}
        credentialId={usageCredentialId}
        credential={data?.credentials.find((c) => c.id === usageCredentialId) ?? null}
        stateFor={stateFor}
        open={usageCredentialId !== null}
        onOpenChange={(open) => {
          if (!open) setUsageCredentialId(null)
        }}
      />
    </div>
  )
}
