// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState, useRef, useEffect, useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { Copy, Plus, Check, RotateCw, Link2, Eraser, Box } from 'lucide-react'
import { toast } from '@/lib/toast'
import { PageHead } from '@/components/page-head'
import { SearchBox, Segmented, Toolbar, UpdatedAgo, type SegmentedOption } from '@/components/toolbar'
import { ApiKeyTable } from '@/components/api-key-table'
import { ApiKeyRow, type KeyStatus } from '@/components/api-key-row'
import { ApiKeyPanelFoot } from '@/components/api-key-panel-foot'
import { Button } from '@/components/ui/button'
import { useQueryClient } from '@tanstack/react-query'
import { useApiKeys, useCreateApiKey, useUpdateApiKey, useDeleteApiKey, useAllUsage, useResetKeyUsage, useRpm, useCredentials, useCredentialBalances, useDailyUsage } from '@/hooks/use-credentials'
import { useCodexAccounts, useCodexEnabled } from '@/hooks/use-codex'
import { codexLabel } from '@/lib/codex'
import { CreateKeyDialog } from '@/components/api-keys/create-key-dialog'
import { EditKeyDialog } from '@/components/api-keys/edit-key-dialog'
import { PurgeDialog } from '@/components/api-keys/purge-dialog'
import { ClientSetupDialog } from '@/components/api-keys/client-setup-dialog'
import {
  deleteApiKey as deleteApiKeyApi,
  resetKeyUsage as resetKeyUsageApi,
  updateApiKey as updateApiKeyApi,
} from '@/api/credentials'
import { extractErrorMessage } from '@/lib/utils'
import { copyToClipboard as writeToClipboard } from '@/lib/clipboard'
import { importToCcSwitch, type CcSwitchApp } from '@/lib/ccswitch'
import { localeTag } from '@/lib/locale'
import { confirmDialog } from '@/components/ui/confirm-dialog'
import type { ApiKeyItem, UsageSummary } from '@/types/api'
import { ApiKeysUsageMetrics } from '@/components/api-keys/usage-metrics'
import { EXPIRING_SOON_MS, ITEMS_PER_PAGE, type KeyStatusFilter, type SortBy } from '@/components/api-keys/panel-constants'
import { cstDateString } from '@/components/daily-shared'
import { getInitialEditDuration, parsePositiveQuota, toDurationDays } from '@/lib/api-key-form'

interface ApiKeysPanelProps {
  onViewDetail: (key: ApiKeyItem) => void
}

export function ApiKeysPanel({ onViewDetail }: ApiKeysPanelProps) {
  const { t } = useTranslation()
  const [createDialogOpen, setCreateDialogOpen] = useState(false)
  const [editingKey, setEditingKey] = useState<ApiKeyItem | null>(null)
  const [newName, setNewName] = useState('')
  const [newMode, setNewMode] = useState<'date' | 'quota'>('date')
  const [newDuration, setNewDuration] = useState<number | null | ''>(1) // 数值，null 表示永不过期
  const [newDurationUnit, setNewDurationUnit] = useState<'days' | 'hours'>('days')
  const [newSpendingLimitInput, setNewSpendingLimitInput] = useState('100')
  const [newLimitUnit, setNewLimitUnit] = useState<'usd' | 'credits'>('usd')
  /** 是否选择"无限额度"，默认开启（不限制消费额度） */
  const [newUnlimited, setNewUnlimited] = useState(true)
  const [newBoundCredentialIds, setNewBoundCredentialIds] = useState<number[]>([])
  const [newBoundCodexIds, setNewBoundCodexIds] = useState<number[]>([])
  const [editName, setEditName] = useState('')
  const [editMode, setEditMode] = useState<'date' | 'quota'>('date')
  const [editDuration, setEditDuration] = useState<number | null | ''>(1)
  // 用户是否主动改过有效期；未改过时不提交 durationDays/expiresAt，
  // 避免旧版固定到期 Key 仅改名称/绑定账号时被静默清除到期时间
  const [editExpiryDirty, setEditExpiryDirty] = useState(false)
  const [editDurationUnit, setEditDurationUnit] = useState<'days' | 'hours'>('days')
  const [editBoundCredentialIds, setEditBoundCredentialIds] = useState<number[]>([])
  const [editBoundCodexIds, setEditBoundCodexIds] = useState<number[]>([])
  const [editSpendingLimitInput, setEditSpendingLimitInput] = useState('100')
  const [editLimitUnit, setEditLimitUnit] = useState<'usd' | 'credits'>('usd')
  const [editUnlimited, setEditUnlimited] = useState(false)
  const [copiedId, setCopiedId] = useState<number | null>(null)
  const [copiedType, setCopiedType] = useState<'cc' | 'codex' | null>(null)
  const [sortBy, setSortBy] = useState<SortBy>('serial')
  const [searchQuery, setSearchQuery] = useState('')
  const [statusFilter, setStatusFilter] = useState<KeyStatusFilter>('all')
  /** 跨页保留的勾选集合（与账号管理页一致） */
  const [selectedIds, setSelectedIds] = useState<Set<number>>(new Set())
  const [currentPage, setCurrentPage] = useState(1)
  const [batching, setBatching] = useState(false)
  const [purgeDialogOpen, setPurgeDialogOpen] = useState(false)
  /** 「使用密钥」弹窗的目标 Key；非空即打开 */
  const [useKeyTarget, setUseKeyTarget] = useState<ApiKeyItem | null>(null)
  const [purging, setPurging] = useState(false)
  const [createCredDropdownOpen, setCreateCredDropdownOpen] = useState(false)
  const [editCredDropdownOpen, setEditCredDropdownOpen] = useState(false)
  const [credSearchQuery, setCredSearchQuery] = useState('')
  const createCredDropdownRef = useRef<HTMLDivElement>(null)
  const editCredDropdownRef = useRef<HTMLDivElement>(null)

  const unitLabel = (unit: 'days' | 'hours') => t(unit === 'hours' ? 'apiKeys.hoursUnit' : 'apiKeys.daysUnit')

  const formatDuration = (days: number) => {
    if (days < 1) {
      const hours = Math.round(days * 24 * 100) / 100
      return `${hours} ${t('apiKeys.hoursUnit')}`
    }
    return `${days} ${t('apiKeys.daysUnit')}`
  }

  const { data: credentials } = useCredentials()
  const { data: codexEnabledData } = useCodexEnabled()
  const codexOn = codexEnabledData?.enabled === true
  const { data: codexData } = useCodexAccounts(codexOn)
  const codexMap = new Map((codexData?.accounts ?? []).map((a) => [a.id, a]))
  const { data: apiKeys, isLoading, refetch: refetchKeys } = useApiKeys()
  const { data: usageData, isError: usageError, dataUpdatedAt, refetch: refetchUsage } = useAllUsage()
  const { data: rpmData } = useRpm()
  const { data: dailyUsageData } = useDailyUsage()
  const queryClient = useQueryClient()
  const { mutate: createKey, isPending: isCreating } = useCreateApiKey()
  const { mutate: updateKey, isPending: isUpdatingKey } = useUpdateApiKey()
  const { mutate: deleteKey } = useDeleteApiKey()
  const { mutate: resetUsage } = useResetKeyUsage()

  // 构建 credential id -> CredentialStatusItem 映射
  const credentialMap = new Map(
    (credentials?.credentials ?? []).map((c) => [c.id, c])
  )

  // 批量查询所有凭据余额（含未绑定的，供下拉选择时展示）
  const allCredIds = (credentials?.credentials ?? []).map((c) => c.id)
  const credentialBalanceMap = useCredentialBalances(allCredIds)

  // 点击外部关闭下拉
  useEffect(() => {
    const handler = (e: MouseEvent) => {
      if (createCredDropdownRef.current && !createCredDropdownRef.current.contains(e.target as Node)) {
        setCreateCredDropdownOpen(false)
      }
      if (editCredDropdownRef.current && !editCredDropdownRef.current.contains(e.target as Node)) {
        setEditCredDropdownOpen(false)
      }
    }
    document.addEventListener('mousedown', handler)
    return () => document.removeEventListener('mousedown', handler)
  }, [])

  // 构建 key_id -> usage 的映射
  const usageMap = new Map<number, UsageSummary>()
  usageData?.forEach((u) => usageMap.set(u.apiKeyId, u))

  const handleResetUsage = async (key: ApiKeyItem) => {
    if (!(await confirmDialog(t('apiKeys.confirmResetUsage', { name: key.name })))) return
    resetUsage(key.id, {
      onSuccess: () => toast.success(t('apiKeys.toastUsageReset')),
      onError: (err) => toast.error(extractErrorMessage(err)),
    })
  }

  const getKeyStatus = (key: ApiKeyItem): KeyStatus => {
    if (!key.enabled) return 'disabled'
    if (key.expiresAt && new Date(key.expiresAt) <= new Date()) return 'expired'
    return 'active'
  }

  // 获取所有无效 Key（已禁用 + 已过期）
  const invalidKeys = (apiKeys ?? []).filter((k) => {
    const s = getKeyStatus(k)
    return s === 'disabled' || s === 'expired'
  })

  const handlePurge = async () => {
    setPurging(true)
    let deleted = 0
    for (const key of invalidKeys) {
      try {
        await deleteApiKeyApi(key.id)
        deleted++
      } catch {
        // 单个失败不中断
      }
    }
    setPurging(false)
    setPurgeDialogOpen(false)
    queryClient.invalidateQueries({ queryKey: ['apiKeys'] })
    queryClient.invalidateQueries({ queryKey: ['apiKeyUsage'] })
    toast.success(t('apiKeys.toastPurgeSuccess', { count: deleted }))
  }

  /** 跳转 cc-switch 导入本行 Key；协议未注册时退化为提示 + 复制链接 */
  const handleImportToCcSwitch = (app: CcSwitchApp, apiKey: ApiKeyItem) => {
    importToCcSwitch(
      app,
      { apiKey: apiKey.key, keyName: apiKey.name },
      {
        onNotInstalled: (link) => {
          toast.error(t('apiKeys.ccSwitchNotInstalled'), {
            duration: 6000,
            action: {
              label: t('apiKeys.ccSwitchCopyLink'),
              onClick: () => {
                void writeToClipboard(link)
              },
            },
          })
        },
      }
    )
  }
  const copyToClipboard = async (text: string, target: 'cc' | 'codex' | number) => {
    await writeToClipboard(text)
    if (target === 'cc' || target === 'codex') {
      setCopiedType(target)
      setTimeout(() => setCopiedType(null), 2000)
    } else {
      setCopiedId(target)
      setTimeout(() => setCopiedId(null), 2000)
    }
    toast.success(t('apiKeys.toastCopiedToClipboard'))
  }

  const openCreate = () => {
    setNewName('')
    setNewMode('date')
    setNewDuration(1)
    setNewDurationUnit('days')
    setNewSpendingLimitInput('100')
    setNewLimitUnit('usd')
    setNewUnlimited(true)
    setNewBoundCredentialIds([])
    setNewBoundCodexIds([])
    setCreateCredDropdownOpen(false)
    setCredSearchQuery('')
    setCreateDialogOpen(true)
  }

  const handleCreate = () => {
    if (newMode === 'date' && newDuration !== null && (typeof newDuration !== 'number' || newDuration < 1)) {
      return
    }
    const parsedQuota = parsePositiveQuota(newSpendingLimitInput)
    if (newMode === 'quota' && !newUnlimited && parsedQuota === null) {
      return
    }
    createKey(
      {
        name: newName.trim(),
        ...(newMode === 'date'
          ? typeof newDuration === 'number'
            ? { durationDays: toDurationDays(newDuration, newDurationUnit) }
            : {}
          : { spendingLimit: newUnlimited ? null : parsedQuota, limitUnit: newLimitUnit }),
        boundCredentialIds: newBoundCredentialIds.length > 0 ? newBoundCredentialIds : null,
        boundCodexIds: newBoundCodexIds.length > 0 ? newBoundCodexIds : null,
      },
      {
        onSuccess: () => {
          toast.success(t('apiKeys.toastCreateSuccess'))
          setCreateDialogOpen(false)
          setCreateCredDropdownOpen(false)
          setCredSearchQuery('')
          setNewName('')
          setNewMode('date')
          setNewDuration(1)
          setNewDurationUnit('days')
          setNewSpendingLimitInput('100')
          setNewLimitUnit('usd')
          setNewUnlimited(true)
          setNewBoundCredentialIds([])
          setNewBoundCodexIds([])
        },
        onError: (err) => toast.error(t('apiKeys.toastCreateFailed', { message: extractErrorMessage(err) })),
      }
    )
  }

  const handleUpdate = () => {
    if (!editingKey) return
    const trimmedName = editName.trim()
    if (!trimmedName || editNameConflict) return
    const data: Record<string, unknown> = { name: trimmedName }
    if (editMode === 'date') {
      if (!editExpiryDirty) {
        // 用户未触碰有效期控件：不提交有效期字段，保留现有 durationDays/expiresAt
      } else if (editDuration === '') {
        return
      } else if (editDuration !== null) {
        data.durationDays = toDurationDays(Number(editDuration), editDurationUnit)
        // 活跃 Key 不清除 expiresAt，由后端增量计算
        if (getKeyStatus(editingKey) !== 'active') {
          data.expiresAt = null
        }
      } else {
        data.durationDays = null
        data.expiresAt = null
      }
      data.spendingLimit = null // 清除额度限制
    } else {
      const parsedQuota = parsePositiveQuota(editSpendingLimitInput)
      if (!editUnlimited && parsedQuota === null) return
      data.spendingLimit = editUnlimited ? null : parsedQuota
      data.limitUnit = editLimitUnit
      data.expiresAt = null // 清除过期时间
      data.durationDays = null // 清除有效期
    }
    data.boundCredentialIds = editBoundCredentialIds.length > 0 ? editBoundCredentialIds : null
    data.boundCodexIds = editBoundCodexIds.length > 0 ? editBoundCodexIds : null
    updateKey(
      { id: editingKey.id, data },
      {
        onSuccess: () => {
          toast.success(t('apiKeys.toastUpdated'))
          setEditingKey(null)
          setEditCredDropdownOpen(false)
          setCredSearchQuery('')
        },
        onError: (err) => toast.error(t('apiKeys.toastUpdateFailed', { message: extractErrorMessage(err) })),
      }
    )
  }

  const handleToggleEnabled = (key: ApiKeyItem) => {
    updateKey(
      { id: key.id, data: { enabled: !key.enabled } },
      {
        onSuccess: () => toast.success(key.enabled ? t('apiKeys.statusDisabled') : t('apiKeys.toastEnabled')),
        onError: (err) => toast.error(extractErrorMessage(err)),
      }
    )
  }

  const handleDelete = async (key: ApiKeyItem) => {
    if (!(await confirmDialog(t('apiKeys.confirmDelete', { name: key.name })))) return
    deleteKey(key.id, {
      onSuccess: () => toast.success(t('apiKeys.toastDeleted')),
      onError: (err) => toast.error(extractErrorMessage(err)),
    })
  }

  const openEdit = (key: ApiKeyItem) => {
    setEditingKey(key)
    setEditName(key.name)
    setEditExpiryDirty(false)
    setEditCredDropdownOpen(false)
    setCredSearchQuery('')
    const initDur = getInitialEditDuration(key)
    setEditDuration(initDur.duration)
    setEditDurationUnit(initDur.unit)
    // 根据 key 类型设置编辑模式
    if (key.spendingLimit != null) {
      setEditMode('quota')
      setEditUnlimited(false)
      setEditSpendingLimitInput(String(key.spendingLimit))
      setEditLimitUnit(key.limitUnit ?? 'usd')
    } else {
      setEditMode('date')
      setEditUnlimited(false)
      setEditSpendingLimitInput('100')
      setEditLimitUnit(key.limitUnit ?? 'usd')
    }
    setEditBoundCredentialIds(key.boundCredentialIds ?? [])
    setEditBoundCodexIds(key.boundCodexIds ?? [])
  }

  const resetEditExpiry = () => {
    if (!editingKey) return
    const initDur = getInitialEditDuration(editingKey)
    setEditDuration(initDur.duration)
    setEditDurationUnit(initDur.unit)
    setEditExpiryDirty(false)
  }

  const formatDate = (dateStr: string) => {
    return new Date(dateStr).toLocaleString(localeTag(), {
      year: 'numeric', month: '2-digit', day: '2-digit',
      hour: '2-digit', minute: '2-digit',
    })
  }

  // 检查当前输入的名称是否与已有名称冲突（首尾空格归一后精确比较）
  const nameConflict = (() => {
    const trimmed = newName.trim()
    if (!trimmed) return false
    return (apiKeys ?? []).some((k) => k.name.trim() === trimmed)
  })()

  const editNameConflict = (() => {
    if (!editingKey) return false
    const trimmed = editName.trim()
    if (!trimmed || trimmed === editingKey.name.trim()) return false
    return (apiKeys ?? []).some((k) => k.id !== editingKey.id && k.name.trim() === trimmed)
  })()

  // refetch() 不抛异常（TanStack Query 默认 throwOnError: false），故检查返回结果的 isError 而非 try/catch
  const handleRefresh = async () => {
    const results = await Promise.all([refetchKeys(), refetchUsage()])
    const failed = results.find((r) => r.isError)
    if (failed) {
      toast.error(extractErrorMessage(failed.error))
      return
    }
    toast.success(t('apiKeys.toastRefreshed'))
  }

  // ===== 指标条派生 =====
  const allKeys = apiKeys ?? []
  const statusOf = new Map<number, KeyStatus>(allKeys.map((k) => [k.id, getKeyStatus(k)]))
  const statusCounts: Record<KeyStatusFilter, number> = {
    all: allKeys.length,
    active: 0,
    disabled: 0,
    expired: 0,
  }
  allKeys.forEach((k) => {
    const s = statusOf.get(k.id)
    if (s) statusCounts[s] += 1
  })

  const nowMs = Date.now()
  // 已过期的不再计入「即将到期」（left > 0 过滤）
  const expiringSoonCount = allKeys.filter((k) => {
    if (!k.expiresAt) return false
    const left = new Date(k.expiresAt).getTime() - nowMs
    return left > 0 && left <= EXPIRING_SOON_MS
  }).length

  // 顶部使用全局日报，日期与各 Key 的用量统一按 UTC+8 计算。
  const today = cstDateString(0, nowMs)
  const yesterday = cstDateString(1, nowMs)
  const todayStats = dailyUsageData?.find((d) => d.date === today) ?? null
  const yesterdayStats = dailyUsageData?.find((d) => d.date === yesterday) ?? null
  const todayRequests = dailyUsageData ? todayStats?.totalRequests ?? 0 : null
  const requestsDeltaPercent =
    todayRequests !== null && yesterdayStats && yesterdayStats.totalRequests > 0
      ? ((todayRequests - yesterdayStats.totalRequests) / yesterdayStats.totalRequests) * 100
      : null
  const requestTrend = (dailyUsageData ?? [])
    .slice()
    .sort((a, b) => a.date.localeCompare(b.date))
    .slice(-7)
    .map((d) => d.totalRequests)

  // 累计口径限于当前 Key 集合，已删除 Key 的历史用量不计入
  const cumulative = allKeys.reduce(
    (acc, k) => {
      const u = usageMap.get(k.id)
      if (u) {
        acc.requests += u.totalRequests
        acc.tokens += u.totalInputTokens + u.totalOutputTokens
      }
      return acc
    },
    { requests: 0, tokens: 0 }
  )
  const earliestCreated = allKeys.reduce<string | null>(
    (min, k) => (min === null || k.createdAt < min ? k.createdAt : min),
    null
  )
  const sinceLabel = earliestCreated
    ? new Date(earliestCreated).toLocaleDateString(localeTag(), { month: '2-digit', day: '2-digit' })
    : null

  // 配额占用最高：按 limitUnit 分流计量口径（credits 比 totalCredits，usd 比 totalCost）
  const topQuota = allKeys.reduce<{ name: string; used: number; limit: number; unit: 'usd' | 'credits'; percent: number } | null>(
    (top, k) => {
      if (k.spendingLimit == null || k.spendingLimit <= 0) return top
      const u = usageMap.get(k.id)
      const used = k.limitUnit === 'credits' ? u?.totalCredits ?? 0 : u?.totalCost ?? 0
      const percent = (used / k.spendingLimit) * 100
      if (top !== null && top.percent >= percent) return top
      return { name: k.name, used, limit: k.spendingLimit, unit: k.limitUnit, percent }
    },
    null
  )

  const statusSegments: SegmentedOption<KeyStatusFilter>[] = [
    { key: 'all', label: t('credentials.filterAll'), count: statusCounts.all },
    { key: 'active', label: t('apiKeys.statusActive'), pipClass: 'bg-ok', count: statusCounts.active },
    { key: 'disabled', label: t('apiKeys.statusDisabled'), pipClass: 'bg-ink-3', count: statusCounts.disabled },
    { key: 'expired', label: t('apiKeys.statusExpired'), pipClass: 'bg-warn', count: statusCounts.expired },
  ]
  const sortSegments: SegmentedOption<SortBy>[] = [
    { key: 'serial', label: t('apiKeys.sortSerial') },
    { key: 'cost-desc', label: t('apiKeys.sortCostDesc') },
    { key: 'cost-asc', label: t('apiKeys.sortCostAsc') },
  ]

  // 不做 useMemo：statusOf 依赖 getKeyStatus 内的当前时间，缓存会让筛选结果与实时状态徽章脱节
  const filteredKeys = (apiKeys ?? []).filter((key) => {
    if (statusFilter !== 'all' && statusOf.get(key.id) !== statusFilter) return false
    if (!searchQuery.trim()) return true
    const q = searchQuery.trim().toLowerCase()
    const serialStr = String(key.id).padStart(3, '0')
    return serialStr.includes(q) || String(key.id).includes(q) || key.name.toLowerCase().includes(q)
  })

  const isFiltered = searchQuery.trim() !== '' || statusFilter !== 'all'

  // 筛选/排序变化后回到首页，避免停留在已不存在的页码上
  useEffect(() => {
    setCurrentPage(1)
  }, [searchQuery, statusFilter, sortBy])

  // usageData 是排序依据（usageMap 每次渲染重建，不能进依赖数组）
  // 注：filteredKeys 每次渲染都是新数组引用，此处缓存实质不生效，仅作意图声明；
  //     当前量级（几十到几百条 Key）排序开销可忽略，不为此引入节流时间源
  const sorted = useMemo(() => {
    const costOf = (k: ApiKeyItem) => usageMap.get(k.id)?.totalCost ?? 0
    return [...filteredKeys].sort((a, b) => {
      if (sortBy === 'cost-desc') return costOf(b) - costOf(a)
      if (sortBy === 'cost-asc') return costOf(a) - costOf(b)
      // 序号升序：id 越小越靠前（id 即「名称」列下方的 #001/#002 编号）
      return a.id - b.id
    })
  }, [filteredKeys, sortBy, usageData])

  const totalPages = Math.max(1, Math.ceil(sorted.length / ITEMS_PER_PAGE))
  // 删除后总页数可能收缩，钳制到有效范围而不改 state（避免额外一轮渲染）
  const page = Math.min(currentPage, totalPages)
  const paged = sorted.slice((page - 1) * ITEMS_PER_PAGE, page * ITEMS_PER_PAGE)

  const allPagedSelected = paged.length > 0 && paged.every((k) => selectedIds.has(k.id))
  const somePagedSelected = !allPagedSelected && paged.some((k) => selectedIds.has(k.id))
  // 行内单条删除不会清理 selectedIds，计数与批量操作一律以现存 Key 为准，避免对已删除 id 发请求
  const selectedExistingIds = allKeys.filter((k) => selectedIds.has(k.id)).map((k) => k.id)
  const selectedEnabledCount = allKeys.filter((k) => selectedIds.has(k.id) && k.enabled).length

  const toggleSelect = (id: number) => {
    setSelectedIds((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  const toggleSelectPage = () => {
    setSelectedIds((prev) => {
      const next = new Set(prev)
      if (allPagedSelected) paged.forEach((k) => next.delete(k.id))
      else paged.forEach((k) => next.add(k.id))
      return next
    })
  }

  /** 批量操作：逐个串行调用，单个失败不中断，结束后统一失效缓存并清空勾选 */
  const runBatch = async (ids: number[], op: (id: number) => Promise<unknown>, successKey: string) => {
    setBatching(true)
    let done = 0
    for (const id of ids) {
      try {
        await op(id)
        done++
      } catch {
        // 单个失败不中断
      }
    }
    setBatching(false)
    queryClient.invalidateQueries({ queryKey: ['apiKeys'] })
    queryClient.invalidateQueries({ queryKey: ['apiKeyUsage'] })
    setSelectedIds(new Set())
    if (done < ids.length) {
      toast.warning(t('apiKeys.toastBatchPartial', { done, total: ids.length }))
      return
    }
    toast.success(t(successKey, { count: done }))
  }

  const handleBatchDisable = async () => {
    const ids = allKeys.filter((k) => selectedIds.has(k.id) && k.enabled).map((k) => k.id)
    if (ids.length === 0) return
    if (!(await confirmDialog(t('apiKeys.confirmBatchDisable', { count: ids.length })))) return
    void runBatch(ids, (id) => updateApiKeyApi(id, { enabled: false }), 'apiKeys.toastBatchDisabled')
  }

  const handleBatchResetUsage = async () => {
    const ids = selectedExistingIds
    if (ids.length === 0) return
    if (!(await confirmDialog(t('apiKeys.confirmBatchReset', { count: ids.length })))) return
    void runBatch(ids, resetKeyUsageApi, 'apiKeys.toastBatchReset')
  }

  /** 表格无独立到期列，把有效期说明降级为状态徽章的 title */
  const statusTitleOf = (key: ApiKeyItem): string | undefined => {
    if (key.durationDays != null && key.expiresAt) {
      return t('apiKeys.expiresWithDuration', {
        date: formatDate(key.expiresAt),
        duration: formatDuration(key.durationDays),
      })
    }
    if (key.expiresAt) return t('apiKeys.expiresLabel', { date: formatDate(key.expiresAt) })
    return undefined
  }

  /** 剩余天数（向上取整，最少 1 天）；已过期返回 null */
  const expiringInDaysOf = (key: ApiKeyItem): number | null => {
    if (!key.expiresAt) return null
    const left = new Date(key.expiresAt).getTime() - nowMs
    if (left <= 0) return null
    return Math.max(1, Math.ceil(left / 86_400_000))
  }

  const boundOf = (key: ApiKeyItem) => [
    ...(key.boundCredentialIds ?? []).map((id) => {
      const bal = credentialBalanceMap.get(id)
      return {
        label: credentialMap.get(id)?.email ?? `#${id}`,
        balance: bal
          ? t('apiKeys.boundBalanceCompact', {
              remaining: bal.remaining.toFixed(2),
              limit: bal.usageLimit.toFixed(2),
              percent: Math.max(0, 100 - bal.usagePercentage).toFixed(0),
            })
          : null,
      }
    }),
    ...(codexOn ? (key.boundCodexIds ?? []) : []).map((id) => {
      const account = codexMap.get(id)
      return { label: `Codex · ${account ? codexLabel(account) : `#${id}`}`, balance: null }
    }),
  ]

  return (
    // 桌面端转为列向 flex 并锁定视口高度：ApiKeyTable 的 flex-1 依赖父级为 flex 容器，
    // 否则面板高度随行数变化，数据到达瞬间表格由「空态 199px」缩为「2 行 157px」造成整页位移。
    // 手机端保持内容流（表格本身就是长列表，不内滚），由既有 <768px 媒体查询接管。
    <div className="md:flex md:h-[calc(100vh-56px)] md:min-h-[560px] md:flex-col">
      {/* 页头（设计稿 .head）：面包屑 + 19px 标题 + 同基线副标题 + 右侧状态标签 */}
      <PageHead
        crumb={[t('dashboard.navMain'), t('apiKeys.pageTitle')]}
        title={t('apiKeys.pageTitle')}
        note={t('apiKeys.pageSubtitle')}
        actions={
          <>
            <span className="inline-flex h-5 shrink-0 items-center gap-[5px] rounded-md border border-transparent bg-ok-soft px-[7px] text-[11px] font-semibold text-ok">
              <span className="h-[5px] w-[5px] shrink-0 animate-pulse rounded-full bg-ok ring-[2.5px] ring-ok-soft" aria-hidden="true" />
              {t('apiKeys.serviceRunningTag')}
            </span>
          </>
        }
      />

      {/* 连接卡（设计稿 .conn）：客户端接入所需的 Base URL 与兼容协议一次给全。
          设计稿右侧的「在新窗口打开」未实现 —— 本服务无可浏览端点（/v1/* 均需认证），渲染即死交互 */}
      <section className="flex shrink-0 flex-wrap items-center gap-x-5 gap-y-3 rounded-[14px] border border-transparent bg-chat-canvas px-[18px] py-3.5 shadow-hair">
        <div className="min-w-0">
          <div className="flex items-center gap-1.5 text-[10.5px] font-semibold tracking-[.07em] text-ink-3">
            <span className="grid size-[18px] shrink-0 place-items-center rounded-[5px] bg-brand-soft text-brand">
              <Link2 className="size-[11px]" />
            </span>
            {t('apiKeys.connCcBaseUrlLabel')}
            {/* 标题行复制按钮：copiedType 反馈复制成功；max-lg 扩大触屏点击区（视觉尺寸不变） */}
            <button
              type="button"
              aria-label={t('apiKeys.connCopyCcUrl')}
              title={t('apiKeys.connCopyCcUrl')}
              onClick={() => copyToClipboard(window.location.origin, 'cc')}
              className="relative inline-flex size-5 flex-none items-center justify-center rounded-[5px] bg-surface-3/70 transition-colors after:absolute after:-inset-2 after:content-[''] hover:bg-surface-3 hover:text-ink focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand max-lg:after:-inset-[14px]"
            >
              {copiedType === 'cc' ? <Check className="size-[11px] text-ok" /> : <Copy className="size-[11px]" />}
            </button>
          </div>
          <div className="mt-1.5 truncate font-mono text-[13.5px] font-medium tracking-[-.01em]">
            <span className="text-ink-3">{`${window.location.protocol}//`}</span>
            {window.location.host}
          </div>
        </div>
        <span aria-hidden="true" className="mx-0.5 hidden w-[0.5px] self-stretch bg-hairline sm:block" />
        <div className="min-w-0">
          <div className="flex items-center gap-1.5 text-[10.5px] font-semibold tracking-[.07em] text-ink-3">
            <span className="grid size-[18px] shrink-0 place-items-center rounded-[5px] bg-brand-soft text-brand">
              <Link2 className="size-[11px]" />
            </span>
            {t('apiKeys.connCodexBaseUrlLabel')}
            <button
              type="button"
              aria-label={t('apiKeys.connCopyCodexUrl')}
              title={t('apiKeys.connCopyCodexUrl')}
              onClick={() => copyToClipboard(`${window.location.origin}/v1`, 'codex')}
              className="relative inline-flex size-5 flex-none items-center justify-center rounded-[5px] bg-surface-3/70 transition-colors after:absolute after:-inset-2 after:content-[''] hover:bg-surface-3 hover:text-ink focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand max-lg:after:-inset-[14px]"
            >
              {copiedType === 'codex' ? <Check className="size-[11px] text-ok" /> : <Copy className="size-[11px]" />}
            </button>
          </div>
          <div className="mt-1.5 truncate font-mono text-[13.5px] font-medium tracking-[-.01em]">
            <span className="text-ink-3">{`${window.location.protocol}//`}</span>
            {window.location.host}
            <span className="text-ink-3">/v1</span>
          </div>
        </div>
        <span aria-hidden="true" className="mx-0.5 hidden w-[0.5px] self-stretch bg-hairline sm:block" />
        <div className="min-w-0">
          <div className="flex items-center gap-1.5 text-[10.5px] font-semibold uppercase tracking-[.07em] text-ink-3">
            <span className="grid size-[18px] shrink-0 place-items-center rounded-[5px] bg-surface-3 text-ink-2">
              <Box className="size-[11px]" />
            </span>
            {t('apiKeys.connProtocolLabel')}
          </div>
          <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
            {['Anthropic Messages', 'Claude Code /cc/v1', 'Codex Responses', 'OpenAI Chat'].map((protocol) => (
              <span
                key={protocol}
                className="whitespace-nowrap rounded-[6px] border-[0.5px] border-hairline bg-surface-2 px-2 py-0.5 text-[10.5px] font-semibold tracking-[.02em] text-ink-2"
              >
                {protocol}
              </span>
            ))}
          </div>
        </div>
      </section>
      {/* 指标条（设计稿 .metrics） */}
      <ApiKeysUsageMetrics
        statusCounts={statusCounts}
        expiringSoonCount={expiringSoonCount}
        todayRequests={todayRequests}
        requestsDeltaPercent={requestsDeltaPercent}
        requestTrend={requestTrend}
        cumulative={cumulative}
        todayStats={todayStats}
        sinceLabel={sinceLabel}
        topQuota={topQuota}
      />

      {/* 操作条（设计稿 .actionbar）：危险操作用竖分隔线隔离并染红；「导出配置」依赖未实现的后端能力，不渲染 */}
      <div className="flex flex-wrap items-center gap-[7px] pt-[15px]">
        <Button variant="outline" onClick={handleRefresh}>
          <RotateCw />
          {t('apiKeys.refreshList')}
        </Button>
        {/* 分隔线随危险按钮一起显隐，无无效 Key 时不留孤立竖线 */}
        {invalidKeys.length > 0 && (
          <>
            <span aria-hidden="true" className="mx-0.5 h-[19px] w-[0.5px] shrink-0 bg-hairline-2" />
            <Button variant="destructive" onClick={() => setPurgeDialogOpen(true)}>
              <Eraser />
              {t('apiKeys.purgeButton', { count: invalidKeys.length })}
            </Button>
          </>
        )}
        <div className="ml-auto flex items-center gap-2">
          <Segmented value={sortBy} onChange={setSortBy} groupLabel={t('apiKeys.sortGroupLabel')} options={sortSegments} />
          <Button onClick={openCreate}>
            <Plus />
            {t('apiKeys.createButton')}
          </Button>
        </div>
      </div>

      {/* 工具条（设计稿 .toolbar） */}
      <Toolbar>
        <SearchBox
          value={searchQuery}
          onChange={setSearchQuery}
          placeholder={t('apiKeys.searchPlaceholder')}
          clearLabel={t('credentials.searchClear')}
        />
        <Segmented
          value={statusFilter}
          onChange={setStatusFilter}
          groupLabel={t('credentials.filterGroupLabel')}
          options={statusSegments}
        />
        <UpdatedAgo dataUpdatedAt={dataUpdatedAt} />
      </Toolbar>

      {/* 表格（设计稿 #p-keys .panel）：11 列 + sticky 表头 + 面板脚分页 */}
      <ApiKeyTable
        rowCount={paged.length}
        emptyLoading={isLoading}
        emptyText={
          isLoading ? t('common.loading') : allKeys.length === 0 ? t('apiKeys.emptyNoKeys') : t('apiKeys.emptyNoMatch')
        }
        allSelected={allPagedSelected}
        someSelected={somePagedSelected}
        onToggleSelectAll={toggleSelectPage}
        isFiltered={isFiltered}
        onClearFilters={() => {
          setSearchQuery('')
          setStatusFilter('all')
        }}
        footer={
          <ApiKeyPanelFoot
            selectedCount={selectedExistingIds.length}
            selectedEnabledCount={selectedEnabledCount}
            busy={batching}
            onBatchDisable={handleBatchDisable}
            onBatchResetUsage={handleBatchResetUsage}
            onDeselectAll={() => setSelectedIds(new Set())}
            totalCount={sorted.length}
            isFiltered={isFiltered}
            page={page}
            totalPages={totalPages}
            itemsPerPage={ITEMS_PER_PAGE}
            onPageChange={setCurrentPage}
          />
        }
      >
        {paged.map((apiKey) => (
          <ApiKeyRow
            key={apiKey.id}
            apiKey={apiKey}
            status={statusOf.get(apiKey.id) ?? 'active'}
            statusTitle={statusTitleOf(apiKey)}
            expiringInDays={expiringInDaysOf(apiKey)}
            usage={usageMap.get(apiKey.id)}
            usageReady={usageData !== undefined && !usageError}
            rpm={rpmData?.byApiKey?.[String(apiKey.id)] ?? 0}
            bound={boundOf(apiKey)}
            selected={selectedIds.has(apiKey.id)}
            onToggleSelect={() => toggleSelect(apiKey.id)}
            copied={copiedId === apiKey.id}
            createdTitle={t('apiKeys.createdLabel', { date: formatDate(apiKey.createdAt) })}
            onCopy={() => copyToClipboard(apiKey.key, apiKey.id)}
            onImportClaude={() => handleImportToCcSwitch('claude', apiKey)}
            onImportCodex={() => handleImportToCcSwitch('codex', apiKey)}
            onUseKey={() => setUseKeyTarget(apiKey)}
            onViewDetail={() => onViewDetail(apiKey)}
            onEdit={() => openEdit(apiKey)}
            onDelete={() => handleDelete(apiKey)}
            onToggleEnabled={() => handleToggleEnabled(apiKey)}
            togglePending={isUpdatingKey}
            onResetUsage={() => handleResetUsage(apiKey)}
          />
        ))}
      </ApiKeyTable>
      {/* 创建对话框 */}
      <CreateKeyDialog
        open={createDialogOpen}
        onOpenChange={(next) => {
          if (!next) {
            setCreateCredDropdownOpen(false)
            setCredSearchQuery('')
          }
          setCreateDialogOpen(next)
        }}
        newName={newName}
        setNewName={setNewName}
        nameConflict={nameConflict}
        newMode={newMode}
        setNewMode={setNewMode}
        newDuration={newDuration}
        setNewDuration={setNewDuration}
        newDurationUnit={newDurationUnit}
        setNewDurationUnit={setNewDurationUnit}
        newSpendingLimitInput={newSpendingLimitInput}
        setNewSpendingLimitInput={setNewSpendingLimitInput}
        newLimitUnit={newLimitUnit}
        setNewLimitUnit={setNewLimitUnit}
        newUnlimited={newUnlimited}
        setNewUnlimited={setNewUnlimited}
        newBoundCredentialIds={newBoundCredentialIds}
        setNewBoundCredentialIds={setNewBoundCredentialIds}
        newBoundCodexIds={newBoundCodexIds}
        setNewBoundCodexIds={setNewBoundCodexIds}
        credentials={credentials?.credentials}
        credentialBalanceMap={credentialBalanceMap}
        createCredDropdownRef={createCredDropdownRef}
        createCredDropdownOpen={createCredDropdownOpen}
        setCreateCredDropdownOpen={setCreateCredDropdownOpen}
        credSearchQuery={credSearchQuery}
        setCredSearchQuery={setCredSearchQuery}
        unitLabel={unitLabel}
        handleCreate={handleCreate}
        isCreating={isCreating}
      />

      {/* 编辑对话框 */}
      <EditKeyDialog
        editingKey={editingKey}
        setEditingKey={(next) => {
          if (!next) {
            setEditCredDropdownOpen(false)
            setCredSearchQuery('')
          }
          setEditingKey(next)
        }}
        editName={editName}
        setEditName={setEditName}
        nameConflict={editNameConflict}
        editMode={editMode}
        setEditMode={setEditMode}
        editDuration={editDuration}
        setEditDuration={setEditDuration}
        editExpiryDirty={editExpiryDirty}
        setEditExpiryDirty={setEditExpiryDirty}
        onResetExpiry={resetEditExpiry}
        editDurationUnit={editDurationUnit}
        setEditDurationUnit={setEditDurationUnit}
        editBoundCredentialIds={editBoundCredentialIds}
        setEditBoundCredentialIds={setEditBoundCredentialIds}
        editBoundCodexIds={editBoundCodexIds}
        setEditBoundCodexIds={setEditBoundCodexIds}
        editSpendingLimitInput={editSpendingLimitInput}
        setEditSpendingLimitInput={setEditSpendingLimitInput}
        editLimitUnit={editLimitUnit}
        setEditLimitUnit={setEditLimitUnit}
        editUnlimited={editUnlimited}
        setEditUnlimited={setEditUnlimited}
        editingUsage={editingKey ? usageMap.get(editingKey.id) : undefined}
        credentials={credentials?.credentials}
        credentialBalanceMap={credentialBalanceMap}
        editCredDropdownRef={editCredDropdownRef}
        editCredDropdownOpen={editCredDropdownOpen}
        setEditCredDropdownOpen={setEditCredDropdownOpen}
        credSearchQuery={credSearchQuery}
        setCredSearchQuery={setCredSearchQuery}
        unitLabel={unitLabel}
        formatDate={formatDate}
        getKeyStatus={getKeyStatus}
        handleUpdate={handleUpdate}
        isUpdating={isUpdatingKey}
      />

      {/* 清除无效 Key 对话框 */}
      <PurgeDialog
        open={purgeDialogOpen}
        onOpenChange={setPurgeDialogOpen}
        invalidKeys={invalidKeys}
        getKeyStatus={getKeyStatus}
        handlePurge={handlePurge}
        purging={purging}
      />

      {/* 使用密钥：按客户端生成接入配置 */}
      <ClientSetupDialog apiKey={useKeyTarget} onClose={() => setUseKeyTarget(null)} />
    </div>
  )
}
