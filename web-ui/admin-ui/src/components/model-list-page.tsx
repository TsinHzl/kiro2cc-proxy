// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { Fragment, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from '@/lib/toast'
import { Boxes, CheckCircle2, Copy, ExternalLink, Gauge, Layers, Loader2, RotateCw, SearchX } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { CodexIcon } from '@/components/brand-icons'
import { FootSep, Metric, MetricFoot, MetricValue, MetricsBar } from '@/components/metrics'
import { PageHead } from '@/components/page-head'
import { SearchBox, Segmented, UpdatedAgo } from '@/components/toolbar'
import { CELL, PANEL, PANEL_FOOT, ROW_HOVER, TH_BASE, TableScroll } from '@/components/table-kit'
import { TAG_BASE } from '@/components/api-key-row'
import { useModels } from '@/hooks/use-credentials'
import { useCodexAccountModels, useCodexEnabled } from '@/hooks/use-codex'
import { useTheme } from '@/hooks/use-theme'
import { copyToClipboard } from '@/lib/clipboard'
import { KIRO_MODELS_DOC_URL } from '@/lib/constants'
import { extractErrorMessage } from '@/lib/utils'
import { localeTag } from '@/lib/locale'
import type { ModelItem, ModelPricing } from '@/types/api'
import {
  AUTO_MODEL_ID,
  FAMILY_AUTO,
  familyBrand,
  familyLabel,
  formatRate,
  formatRateRange,
  groupByFamily,
  groupByFamilyWith,
  inputModalities,
  modalityEmptyState,
  rateRange,
  type InputModality,
} from '@/lib/model-family'

/** 8192 → 8.2K、32000 → 32K（设计稿以 K 为单位展示 Token 上限；formatTokenCount 只做千分位） */
function formatK(n: number): string {
  if (n < 1000) return String(n)
  const k = n / 1000
  return `${Number.isInteger(k) ? k : k.toFixed(1)}K`
}

/** 复制用的模型 ID：点号统一转连字符（claude-opus-5.5 → claude-opus-5-5）；列表展示仍保留上游原文 */
function toCopyModelId(id: string): string {
  return id.replace(/\./g, '-')
}

/** 「最近新增」窗口（天），与后端 src/admin/model_release.rs 的口径保持一致 */
const RECENT_WINDOW_DAYS = 14

/** 发布日期是否落在「最近新增」窗口内（按当前时间实时判定，避免页面久留后徽章不消失） */
function isRecentlyAdded(releasedAt: string | null | undefined): boolean {
  if (releasedAt == null || releasedAt === '') return false
  const released = Date.parse(releasedAt)
  if (Number.isNaN(released)) return false
  return Date.now() - released < RECENT_WINDOW_DAYS * 86_400_000
}

/** NEW 徽章：渐变胶囊。色值全部走 --badge-new-* 双轨令牌 —— 浅色为浅青玉渐变（浅底深字），
    深色为实心亮青渐变（亮底深墨）；浅色底 vs 白卡对比不足，另由 --badge-new-line 描边界定轮廓。
    按 index.css 组件类白名单约定以原子类表达 */
const BADGE_NEW =
  'inline-flex flex-none items-center justify-center h-4 whitespace-nowrap rounded-full px-1.5 ' +
  'text-[9.5px] font-bold leading-none tracking-[.06em] text-[color:var(--badge-new-fg)] ' +
  'bg-[linear-gradient(135deg,var(--badge-new-from)_0%,var(--badge-new-to)_100%)] ' +
  // ring-inset 而非 border：border 会撑大盒模型，h-4 下多 2px 破坏胶囊几何
  'ring-[0.5px] ring-inset ring-[color:var(--badge-new-line)] ' +
  // 「shadow:」类型提示必需：裸 var() 会被 Tailwind boxShadowColor 插件（type 含 any）抢走，
  // 编译成 --tw-shadow-color + --tw-shadow:var(--tw-shadow-colored)，而后者默认 0 0 #0000 → 阴影全丢
  'shadow-[shadow:var(--badge-new-shadow)]'

/** 取首个匹配该倍率的模型名，用于指标卡脚注 */
function rateModelName(models: ModelItem[], rate: number): string {
  const hit = models.find((m) => m.rate_multiplier === rate)
  if (hit === undefined) return '—'
  return hit.display_name !== '' ? hit.display_name : hit.id
}

/** 提供方语义色：主力提供方各占一色，长尾统一弱化（旧实现的 7 色 palette 已收敛到设计令牌） */
const PROVIDER_PIP: Readonly<Record<string, string>> = {
  anthropic: 'bg-brand',
  kiro: 'bg-ok',
  openai: 'bg-ink-2',
}
const PROVIDER_PIP_FALLBACK = 'bg-ink-3'

type RateStatus = 'synced' | 'missing'

/**
 * 「倍率来源」状态 —— 后端在上游 ListAvailableModels 失败时会回退本地静态模型表，
 * 此时 rate_multiplier 全为 null。设计稿的「可用 / 已弃用」无对应字段，故改表此语义。
 */
const RATE_STATUS: Readonly<Record<RateStatus, { cls: string; pip: string; labelKey: string }>> = {
  synced: { cls: 'border-transparent bg-ok-soft text-ok', pip: 'bg-ok', labelKey: 'models.statusRateSynced' },
  missing: { cls: 'border-transparent bg-warn-soft text-warn', pip: 'bg-warn', labelKey: 'models.statusRateMissing' },
}

/** 指标卡脚注最多列出的家族数 */
const FAMILY_PREVIEW = 3
const COLUMN_WIDTHS: (number | undefined)[] = [44, undefined, 118, 124, 96, 158, 140, 108]
const CODEX_COLUMN_WIDTHS = COLUMN_WIDTHS.filter((_, index) => index !== 4 && index !== 5)

/**
 * 单模型定价文案：`$5 / $0.5 / $25`，单位美元/百万 tokens。
 * 列序由表头「输入 / 缓存读取 / 输出」界定，格内不再重复标签。
 * 去掉无意义的尾零（$0.50 → $0.5），0 价（官方未公布缓存价）显示为 `$0`。
 */
function formatPricing(pricing: ModelPricing): string {
  const money = (value: number): string => {
    if (!Number.isFinite(value)) return '—'
    return `$${Number(value.toFixed(4))}`
  }
  return `${money(pricing.input)} / ${money(pricing.cacheRead)} / ${money(pricing.output)}`
}

/** 输入模态徽章：Text 走中性面、Image 走品牌软底 —— 均复用既有设计令牌，不新增色板 */
const MODALITY_TAG: Readonly<Record<InputModality, { cls: string; labelKey: string }>> = {
  text: { cls: 'bg-surface-3 text-ink-2', labelKey: 'models.inputText' },
  image: { cls: 'bg-brand-soft text-brand-ink', labelKey: 'models.inputImage' },
}

/**
 * 输入模态单元：未声明（含静态表回退）展示 `—`，声明了但全不可识别展示 `?`。
 * 两种空态语义不同 —— 前者是上游没给，后者是上游给了本项目不认识的值，不能共用「未返回」文案。
 */
function InputTypesCell({ inputTypes }: { inputTypes?: string[] | null }) {
  const { t } = useTranslation()
  const modalities = inputModalities(inputTypes)
  if (modalities.length === 0) {
    const empty = modalityEmptyState(inputTypes)
    const hint = t(empty.kind === 'unrecognized' ? 'models.inputUnrecognized' : 'models.inputNone', {
      values: empty.kind === 'unrecognized' ? empty.values : undefined,
    })
    return (
      <span role="img" aria-label={hint} title={hint} className="font-mono text-[12px] text-ink-3">
        {empty.kind === 'unrecognized' ? '?' : '—'}
      </span>
    )
  }
  return (
    <div className="flex items-center gap-1 whitespace-nowrap">
      {modalities.map((modality) => {
        const visual = MODALITY_TAG[modality]
        return (
          <span
            key={modality}
            className={`inline-flex h-5 flex-none items-center rounded-[5px] px-[6px] text-[10.5px] font-semibold ${visual.cls}`}
          >
            {t(visual.labelKey)}
          </span>
        )
      })}
    </div>
  )
}

export function ModelListPage({ initialProvider }: { initialProvider: 'kiro' | 'codex' }) {
  const { t } = useTranslation()
  const { theme } = useTheme()
  const { data: config } = useCodexEnabled()
  const [provider, setProvider] = useState(initialProvider)
  const codex = config?.enabled === true && provider === 'codex'
  const kiroList = useModels(!codex)
  const codexList = useCodexAccountModels(codex)
  const { data, isLoading, isFetching, refetch, dataUpdatedAt } = codex ? codexList : kiroList
  const [query, setQuery] = useState('')

  const failed = codexList.data?.failed ?? 0
  const succeeded = codexList.data?.succeeded ?? 0
  const loadFailed = codex && codexList.isError
  const models = loadFailed ? [] : data?.data ?? []
  const columns = codex ? CODEX_COLUMN_WIDTHS : COLUMN_WIDTHS
  const copyId = (id: string) => codex ? id : toCopyModelId(id)
  // auto 为本代理的智能路由伪模型（owned_by=kiro），非上游真实模型，一律不计入统计
  const realModels = models.filter((m) => m.id !== AUTO_MODEL_ID)
  const allRange = rateRange(realModels)
  const maxRate = allRange?.max ?? 0
  const syncedCount = realModels.filter((m) => m.rate_multiplier != null).length
  // 家族统计走品牌口径（Claude 5.x/4.x/3.x 同属 Claude 一族），auto 不计入
  const familyGroups = groupByFamilyWith(models, familyBrand).filter((g) => g.name !== FAMILY_AUTO)
  // auto 为本代理的智能路由伪模型（owned_by=kiro），非真实上游提供方，不计入
  const providerCount = new Set(
    models
      .filter((m) => m.id !== AUTO_MODEL_ID && m.owned_by !== '' && m.owned_by !== 'unknown')
      .map((m) => m.owned_by)
  ).size
  const outputs = realModels.map((m) => m.max_tokens)

  const q = query.trim().toLowerCase()
  const filtered = models.filter(
    (m) => q === '' || m.id.toLowerCase().includes(q) || m.display_name.toLowerCase().includes(q),
  )
  // 序号跨家族连续（设计稿 01…19），故按筛选后的平铺顺序预先编号
  const serials = new Map(filtered.map((m, i) => [m.id, i + 1]))
  const groups = groupByFamily(filtered)

  // refetch 默认不抛异常，失败只体现在返回结果上，须显式检查（与其余页刷新同口径）
  const handleRefresh = async () => {
    const result = await refetch()
    if (result.isError) {
      toast.error(extractErrorMessage(result.error))
      return
    }
    toast.success(t('models.toastRefreshed'))
  }

  const handleCopyId = async (id: string) => {
    try {
      await copyToClipboard(copyId(id))
      toast.success(t('models.toastCopiedId'))
    } catch (error) {
      toast.error(extractErrorMessage(error))
    }
  }

  const handleCopyAll = async () => {
    try {
      await copyToClipboard(models.map((m) => copyId(m.id)).join('\n'))
      toast.success(t('models.toastCopiedIds', { n: models.length }))
    } catch (error) {
      toast.error(extractErrorMessage(error))
    }
  }

  return (
    <div className="flex h-[calc(100vh-56px)] min-h-[480px] flex-col">
      <PageHead
        crumb={[t('dashboard.navMain'), t('models.pageTitle')]}
        title={t('models.pageTitle')}
        note={t(codex ? 'models.codexNote' : 'models.headNote')}
        actions={
          codex ? (
            !loadFailed && failed > 0 && (
              <span role="status" className={`${TAG_BASE} border-transparent bg-warn-soft text-warn`}>
                {t('models.partial', { n: failed })}
              </span>
            )
          ) : models.length > 0 && (
            /* 清单来源徽章：倍率全缺失即代表后端已回退本地静态表 */
            <span
              className={`${TAG_BASE} ${
                syncedCount > 0 ? 'border-transparent bg-ok-soft text-ok' : 'border-transparent bg-warn-soft text-warn'
              }`}
            >
              <span
                className={`size-[5px] flex-none rounded-full ${syncedCount > 0 ? 'bg-ok' : 'bg-warn'}`}
                aria-hidden="true"
              />
              {t(syncedCount > 0 ? 'models.sourceLive' : 'models.sourceFallback')}
            </span>
          )
        }
      />

      <MetricsBar cols={codex ? 3 : 4}>
        <Metric label={t('models.metricTotalLabel')} icon={<Boxes />}>
          <MetricValue value={String(realModels.length)} unit={t('models.unitModels')} />
          <MetricFoot className="truncate">
            <span>{t('models.metricProviders', { n: providerCount })}</span>
            {!codex && outputs.length > 0 && (
              <>
                <FootSep />
                <span>
                  {t('models.metricOutputRange', {
                    min: formatK(Math.min(...outputs)),
                    max: formatK(Math.max(...outputs)),
                  })}
                </span>
              </>
            )}
          </MetricFoot>
        </Metric>

        <Metric label={t('models.metricFamiliesLabel')} icon={<Layers />}>
          <MetricValue value={String(familyGroups.length)} unit={t('models.unitFamilies')} />
          <MetricFoot className="truncate">
            {familyGroups.length === 0 ? (
              <span>{t('models.emptyNoModels')}</span>
            ) : (
              familyGroups.slice(0, FAMILY_PREVIEW).map((group, i) => (
                <span key={group.name} className="flex items-center gap-1.5">
                  {i > 0 && <FootSep />}
                  {familyLabel(group.name, t)}
                  <b className="font-mono font-semibold tabular-nums text-ink-2">{group.models.length}</b>
                </span>
              ))
            )}
            {familyGroups.length > FAMILY_PREVIEW && (
              <>
                <FootSep />
                <span>{t('models.metricFamiliesMore', { n: familyGroups.length - FAMILY_PREVIEW })}</span>
              </>
            )}
          </MetricFoot>
        </Metric>

        {codex ? (
          <Metric label={t('models.accountsQueried')} icon={<CheckCircle2 />}>
            <MetricValue value={isLoading || loadFailed ? '—' : `${succeeded} / ${succeeded + failed}`} />
            <MetricFoot>{t('models.queryRatio')}</MetricFoot>
          </Metric>
        ) : <>
        <Metric label={t('models.metricRateCoverageLabel')} icon={<CheckCircle2 />}>
          <MetricValue
            value={String(syncedCount)}
            unit={t('models.metricRateOfTotal', { total: realModels.length })}
          />
          <MetricFoot className="truncate">
            <span>
              {t(
                syncedCount === 0 && models.length > 0
                  ? 'models.metricRateFallbackNote'
                  : 'models.metricRateLiveNote',
              )}
            </span>
          </MetricFoot>
        </Metric>

        <Metric label={t('models.metricRateRangeLabel')} icon={<Gauge />}>
          <MetricValue
            value={allRange ? formatRate(allRange.min) : '—'}
            unit={allRange && allRange.min !== allRange.max ? `－ ${formatRate(allRange.max)}` : undefined}
          />
          <MetricFoot className="truncate">
            {allRange ? (
              <>
                <span className="truncate">
                  {t('models.metricRateLowest', { name: rateModelName(realModels, allRange.min) })}
                </span>
                <FootSep />
                <span className="truncate">
                  {t('models.metricRateHighest', { name: rateModelName(realModels, allRange.max) })}
                </span>
              </>
            ) : (
              <span>{t('models.metricRateNone')}</span>
            )}
          </MetricFoot>
        </Metric>
        </>}
      </MetricsBar>

      {/* 操作条（设计稿 .actionbar）：「调整倍率」「映射规则」依赖未实现的后端写接口，不渲染 */}
      <div className="flex flex-wrap items-center gap-[7px] pb-[11px] pt-[15px]">
        <SearchBox
          value={query}
          onChange={setQuery}
          placeholder={t('models.searchPlaceholder')}
          clearLabel={t('models.searchClear')}
        />
        <Button variant="outline" onClick={handleRefresh} disabled={isFetching}>
          <RotateCw className={isFetching ? 'animate-spin' : ''} aria-hidden="true" />
          {t('models.refreshList')}
        </Button>
        <Button variant="outline" onClick={handleCopyAll} disabled={models.length === 0}>
          <Copy aria-hidden="true" />
          {t('models.copyAllIds')}
        </Button>
        {!codex && (
          <Button variant="outline" asChild>
            <a href={KIRO_MODELS_DOC_URL} target="_blank" rel="noopener noreferrer">
              <ExternalLink aria-hidden="true" />
              {t('models.officialDocs')}
            </a>
          </Button>
        )}
        {config?.enabled && (
          <Segmented<'kiro' | 'codex'>
            value={provider}
            onChange={(next) => {
              if (next === provider) return
              setProvider(next)
              setQuery('')
            }}
            groupLabel={t('models.providerTabs')}
            options={[
              { key: 'kiro', label: 'Kiro', icon: <img src={`${import.meta.env.BASE_URL}logo-aurora-${theme}.svg`} alt="" className="size-[14px]" /> },
              { key: 'codex', label: 'Codex', icon: <CodexIcon className="size-[14px]" /> },
            ]}
          />
        )}
        {!loadFailed && <UpdatedAgo dataUpdatedAt={dataUpdatedAt} />}
      </div>

      <section className={`flex min-h-0 flex-1 flex-col ${PANEL}`}>
        <TableScroll className="min-h-0 flex-1 overflow-auto">
          <table className="w-full border-separate border-spacing-0 text-[12.5px]">
            <colgroup>
              {columns.map((w, i) => (
                <col key={i} style={w ? { width: w } : undefined} />
              ))}
            </colgroup>
            <thead>
              <tr>
                <th className={TH_BASE}>{t('models.colIndex')}</th>
                <th className={TH_BASE}>{t('models.colModelId')}</th>
                <th className={TH_BASE}>{t('models.colProvider')}</th>
                <th className={TH_BASE}>{t('models.colInputTypes')}</th>
                {!codex && <th className={`${TH_BASE} text-right`}>{t('models.colMaxTokens')}</th>}
                {!codex && <th className={TH_BASE}>{t('models.colRateMultiplier')}</th>}
                <th className={TH_BASE}>{t('models.colPricing')}</th>
                <th className={TH_BASE}>{t('models.colStatus')}</th>
              </tr>
            </thead>
            <tbody className="[&_tr:last-child>td]:border-b-0">
              {filtered.length === 0 ? (
                <tr>
                  <td colSpan={columns.length} className="px-3 py-14">
                    <div className="flex flex-col items-center gap-2.5 text-ink-3">
                      {isLoading ? (
                        <Loader2 className="size-6 animate-spin" aria-hidden="true" />
                      ) : (
                        <SearchX className="size-6" aria-hidden="true" />
                      )}
                      <span className="text-[12.5px]">
                        {loadFailed
                          ? t('models.queryFailed')
                          : isLoading
                          ? t('common.loading')
                          : codex && succeeded === 0
                            ? t('models.noAccounts')
                          : codex && models.length === 0
                            ? t('models.noneSupported')
                          : models.length === 0
                            ? t('models.emptyNoModels')
                            : t('models.emptyNoMatch')}
                      </span>
                    </div>
                  </td>
                </tr>
              ) : (
                groups.map((group) => (
                  <Fragment key={group.name}>
                    {/* 设计稿 .grp 分组行：家族名 + 数量 + 该组倍率区间 */}
                    <tr className="bg-group-row">
                      <td colSpan={codex ? columns.length : columns.length - 1} className="border-b-[0.5px] border-hairline px-3 py-[7px]">
                        <span className="inline-flex items-center gap-1.5 text-[10.5px] font-semibold uppercase tracking-[0.07em] text-ink-2">
                          <Boxes className="size-[13px] flex-none text-ink-3" strokeWidth={1.7} aria-hidden="true" />
                          {familyLabel(group.name, t)}
                          <span className="font-mono text-[10.5px] font-normal tabular-nums text-ink-3">
                            {group.models.length}
                          </span>
                        </span>
                      </td>
                      {!codex && <td colSpan={1} className="border-b-[0.5px] border-hairline px-3 py-[7px] text-left">
                        <span className="whitespace-nowrap font-mono text-[10.5px] tabular-nums text-ink-3">
                          {formatRateRange(rateRange(group.models))}
                        </span>
                      </td>}
                    </tr>
                    {group.models.map((model) => {
                      const rate = model.rate_multiplier
                      const visual = RATE_STATUS[codex || rate != null ? 'synced' : 'missing']
                      // .mult-bar 宽度按占全清单最大倍率的比例；最大倍率为 0 时全部 0 宽
                      const barWidth = rate != null && maxRate > 0 ? (rate / maxRate) * 100 : 0
                      const isTop = rate != null && maxRate > 0 && rate >= maxRate
                      return (
                        <tr key={model.id} className={ROW_HOVER}>
                          <td className={CELL}>
                            <span className="font-mono text-[11px] tabular-nums text-ink-3">
                              {String(serials.get(model.id) ?? 0).padStart(2, '0')}
                            </span>
                          </td>
                          <td className={CELL}>
                            <div className="flex min-w-0 flex-col gap-[3px]">
                              <div className="flex min-w-0 items-center gap-2">
                                <span className="truncate font-mono text-[12px] text-ink">{model.id}</span>
                                <button
                                  type="button"
                                  className="grid size-5 flex-none place-items-center rounded-[5px] text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
                                  title={t('models.copyIdLabel')}
                                  aria-label={t('models.copyIdLabel')}
                                  onClick={() => handleCopyId(model.id)}
                                >
                                  <Copy className="size-[13px]" strokeWidth={1.7} aria-hidden="true" />
                                </button>
                                {isRecentlyAdded(model.released_at) && (
                                  <span className={BADGE_NEW} title={model.released_at ?? ''}>
                                    {t('models.badgeRecentlyAdded')}
                                  </span>
                                )}
                              </div>
                              {model.display_name !== '' && model.display_name !== model.id && (
                                <span className="truncate text-[11px] text-ink-3">{model.display_name}</span>
                              )}
                              {model.description && (
                                <span className="truncate text-[11px] text-ink-3" title={model.description}>
                                  {model.description}
                                </span>
                              )}
                            </div>
                          </td>
                          <td className={CELL}>
                            <span className="inline-flex items-center gap-1.5 whitespace-nowrap text-[11.5px] text-ink-2">
                              <span
                                className={`size-[6px] flex-none rounded-full ${
                                  PROVIDER_PIP[model.owned_by] ?? PROVIDER_PIP_FALLBACK
                                }`}
                                aria-hidden="true"
                              />
                              {model.owned_by}
                            </span>
                          </td>
                          <td className={CELL}>
                            <InputTypesCell inputTypes={model.input_types} />
                          </td>
                          {!codex && <td className={`${CELL} text-right`}>
                            <span
                              className="whitespace-nowrap font-mono text-[12px] tabular-nums text-ink-2"
                              title={model.max_tokens > 0 ? model.max_tokens.toLocaleString(localeTag()) : undefined}
                            >
                              {model.max_tokens > 0 ? formatK(model.max_tokens) : '—'}
                            </span>
                          </td>}
                          {!codex && <td className={CELL}>
                            {rate == null ? (
                              <span className="font-mono text-[12px] text-ink-3">—</span>
                            ) : (
                              <div className="flex items-center gap-2">
                                <span className="block h-[5px] min-w-[48px] flex-1 overflow-hidden rounded-full bg-track">
                                  <span
                                    className={`block h-full rounded-full transition-all duration-300 ${isTop ? 'bg-warn' : 'bg-brand'}`}
                                    style={{ width: `${Math.min(100, Math.max(0, barWidth))}%` }}
                                  />
                                </span>
                                <span
                                  className={`flex-none font-mono text-[12px] font-semibold tabular-nums ${
                                    isTop ? 'text-warn' : 'text-ink'
                                  }`}
                                >
                                  {formatRate(rate)}
                                </span>
                              </div>
                            )}
                          </td>}
                          <td className={CELL}>
                            {model.pricing == null ? (
                              <span className="font-mono text-[12px] text-ink-3">—</span>
                            ) : (
                              <span
                                className="whitespace-nowrap font-mono text-[12px] tabular-nums text-ink-2"
                                title={t('models.colPricingHint')}
                              >
                                {formatPricing(model.pricing)}
                              </span>
                            )}
                          </td>
                          <td className={CELL}>
                            <span className={`${TAG_BASE} ${visual.cls}`}>
                              <span className={`size-[5px] flex-none rounded-full ${visual.pip}`} aria-hidden="true" />
                              {t(visual.labelKey)}
                            </span>
                          </td>
                        </tr>
                      )
                    })}
                  </Fragment>
                ))
              )}
            </tbody>
          </table>
        </TableScroll>

        <div className={PANEL_FOOT}>
          {!codex && <>
            <span>{t('models.footRateNote')}</span>
            <FootSep />
          </>}
          <span>{t('models.footPricingNote')}</span>
          <span className="ml-auto">
            {/* 家族数与顶部指标卡同口径（familyBrand 品牌分组、auto 不计入），避免同一页出现两个不同的数 */}
            {t('models.footTotals', {
              models: filtered.filter((m) => m.id !== AUTO_MODEL_ID).length,
              families: familyGroups.length,
            })}
          </span>
        </div>
      </section>
    </div>
  )
}
