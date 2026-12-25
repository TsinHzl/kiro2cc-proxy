// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Brain, ChevronDown, DatabaseZap, Loader2, SearchX } from 'lucide-react'
import { CELL, ROW_HOVER, TH_BASE } from '@/components/table-kit'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { OutcomeCell, UsageLogDetailDialog } from '@/components/usage-log-detail-dialog'
import { formatTokenCount } from '@/lib/locale'
import {
  cacheHitRate,
  formatCost,
  formatDurationMs,
  modelColorClass,
  recordCredits,
} from '@/lib/usage-log-detail'
import type { GeoInfo } from '@/hooks/use-ip-geo'
import type { UsageRecord } from '@/types/api'

export { formatCost, fallbackCredits } from '@/lib/usage-log-detail'

/**
 * 请求日志表（API Key 详情页 / 每日明细页 / 使用日志页 / 账号详情页共用）。
 *
 * 行可点击 / 键盘触发（Enter / Space），打开单条记录详情弹窗；`.panel` 外壳、`.tscroll`
 * 滚动容器与 `.panel-foot` 由调用方给出。
 */

/** 模型着色走设计令牌：无紫色令牌，opus 归 brand，sonnet 归 ok，haiku 走中性 ink-2 */
export function getModelColor(model: string): string {
  return modelColorClass(model)
}

/**
 * 缓存命中百分比胶囊的展示开关。
 *
 * meteringEvent 当前不返回 cache_read 真值，命中率由 credits 反推；反推在
 * 「实际 credits 高于全未命中基线」时被 clamp 成 0%，会把缓存写入轮误显成 0%。
 * 口径校准前先隐藏，改回 true 即可恢复（图标、函数、i18n 键均保留）。
 */
const SHOW_CACHE_HIT_RATE = false

/** 快慢分档阈值（ms）：首字 ≤1s 快 / ≥5s 慢，耗时 ≤10s 快 / ≥60s 慢 */
const FIRST_TOKEN_FAST_MS = 1_000
const FIRST_TOKEN_SLOW_MS = 5_000
const DURATION_FAST_MS = 10_000
const DURATION_SLOW_MS = 60_000

/** 快/中/慢三档底色（设计令牌，无新增自定义颜色） */
function durationTone(ms: number, fastMs: number, slowMs: number): string {
  if (ms <= fastMs) return 'bg-ok-soft text-ok'
  if (ms >= slowMs) return 'bg-warn-soft text-warn'
  return 'bg-surface-3 text-ink-2'
}

/** 徽章胶囊统一样式：细边框占宽度、小号加粗字号 */
const BADGE_CLS = 'rounded-[4px] border border-transparent px-1 text-[9.5px] font-semibold'

/** 入口协议徽章底色：Anthropic 走中性，OpenAI 走品牌色以在行内可快速区分 */
const PROTOCOL_TONE: Record<NonNullable<UsageRecord['protocol']>, string> = {
  anthropic: 'bg-surface-3 text-ink-2',
  openai: 'bg-brand-soft text-brand',
}

/** 「用时」单元格：流式双徽章（首字/耗时），非流式仅耗时，缺数据以 — 占位保证列宽稳定 */
export function DurationCell({ record }: { record: UsageRecord }) {
  const { t } = useTranslation()
  const first = record.firstTokenMs
  const dur = record.durationMs
  if (first == null && dur == null) return <span className="text-ink-3">—</span>
  return (
    <div className="flex flex-col items-start gap-px">
      {first != null && (
        <span
          className={`${BADGE_CLS} ${durationTone(first, FIRST_TOKEN_FAST_MS, FIRST_TOKEN_SLOW_MS)}`}
          title={t('common.firstTokenLabel')}
        >
          {t('common.firstTokenLabel')} {formatDurationMs(first)}
        </span>
      )}
      {dur != null && (
        <span
          className={`${BADGE_CLS} ${durationTone(dur, DURATION_FAST_MS, DURATION_SLOW_MS)}`}
          title={t('common.durationLabel')}
        >
          {t('common.durationLabel')} {formatDurationMs(dur)}
        </span>
      )}
    </div>
  )
}

const pad2 = (n: number) => String(n).padStart(2, '0')

function LogTime({ iso }: { iso: string }) {
  const date = new Date(iso)
  if (Number.isNaN(date.getTime())) return <span className="text-ink-3">—</span>

  return (
    <time dateTime={iso} className="flex flex-col items-start gap-0.5 whitespace-nowrap tabular-nums leading-tight">
      <span className="text-[12.5px] font-semibold text-ink">
        {`${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`}
      </span>
      <span className="text-[10.5px] text-ink-3">
        {`${date.getFullYear()}/${pad2(date.getMonth() + 1)}/${pad2(date.getDate())}`}
      </span>
    </time>
  )
}

const LOG_COLS: { labelKey: string; num?: boolean }[] = [
  { labelKey: 'common.colTime' },
  { labelKey: 'common.colIp' },
  { labelKey: 'common.colAccount' },
  { labelKey: 'common.colModel' },
  { labelKey: 'common.colResult' },
  { labelKey: 'common.colTokenUsage' },
  { labelKey: 'common.colDuration' },
  { labelKey: 'common.colCost', num: true },
  { labelKey: 'common.colCredits', num: true },
]

export interface TextFilter {
  value: string | null
  options: string[]
  onChange: (value: string | null) => void
}

export type ModelFilter = TextFilter

/** 表头过滤下拉选项：id 为筛选值，label 为主文案，serial 为右侧编号 */
export interface FilterOption {
  id: number
  label: string
  serial: string
}

export interface AccountFilter {
  value: number | null
  options: FilterOption[]
  onChange: (id: number | null) => void
}

/** 不与合法模型名或 IP 冲突。 */
const ALL_VALUES = '\u0001all'

function TextHeaderDropdown({ value, options, onChange, kind }: TextFilter & { kind: 'ip' | 'model' }) {
  const { t } = useTranslation()
  const label = kind === 'ip' ? t('dailyStats.filterIpLabel') : t('dailyStats.filterModelLabel')
  const all = kind === 'ip' ? t('dailyStats.filterAllIps') : t('dailyStats.filterAllModels')
  const allOptions = value && !options.includes(value) ? [value, ...options] : options
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          aria-label={`${label}: ${value ?? all}`}
          className="inline-flex max-w-full items-center gap-1 rounded-[4px] text-left uppercase tracking-[.07em] text-ink-3 transition-colors hover:text-ink focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
        >
          <span>{kind === 'ip' ? t('common.colIp') : t('common.colModel')}</span>
          {value && (
            <span
              className="max-w-[96px] truncate font-mono text-[10px] font-semibold normal-case tracking-normal text-brand"
              title={value}
            >
              {value}
            </span>
          )}
          <ChevronDown className="size-3 shrink-0" aria-hidden="true" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        className="max-h-[min(360px,60vh)] min-w-[188px] max-w-[300px] overflow-y-auto"
      >
        <DropdownMenuRadioGroup
          value={value ?? ALL_VALUES}
          onValueChange={(next) => onChange(next === ALL_VALUES ? null : next)}
        >
          <DropdownMenuRadioItem value={ALL_VALUES}>
            <span className="truncate">{all}</span>
          </DropdownMenuRadioItem>
          {allOptions.map((option) => (
            <DropdownMenuRadioItem key={option} value={option}>
              <span className="min-w-0 flex-1 truncate font-mono" title={option}>{option}</span>
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/** 「全部账号」单选哨兵值 */
const ALL_ACCOUNTS = 'all'

function AccountHeaderDropdown({ value, options, onChange }: AccountFilter) {
  const { t } = useTranslation()
  const selected = value !== null ? options.find((o) => o.id === value) : undefined
  const selectedLabel =
    value === null
      ? t('dailyStats.filterAllAccounts')
      : selected?.label ?? (value < 0 ? `Codex #${-value}` : `#${value}`)
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          aria-label={`${t('dailyStats.filterAccountLabel')}: ${selectedLabel}`}
          className="inline-flex max-w-full items-center gap-1 rounded-[4px] text-left uppercase tracking-[.07em] text-ink-3 transition-colors hover:text-ink focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
        >
          <span>{t('common.colAccount')}</span>
          {value !== null && (
            <span
              className="max-w-[110px] truncate text-[10px] font-semibold normal-case tracking-normal text-brand"
              title={selectedLabel}
            >
              {selectedLabel}
            </span>
          )}
          <ChevronDown className="size-3 shrink-0" aria-hidden="true" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        className="max-h-[min(360px,60vh)] min-w-[188px] max-w-[300px] overflow-y-auto"
      >
        <DropdownMenuRadioGroup
          value={value !== null ? String(value) : ALL_ACCOUNTS}
          onValueChange={(next) => onChange(next === ALL_ACCOUNTS ? null : Number(next))}
        >
          <DropdownMenuRadioItem value={ALL_ACCOUNTS}>
            <span className="truncate">{t('dailyStats.filterAllAccounts')}</span>
          </DropdownMenuRadioItem>
          {options.map((o) => (
            <DropdownMenuRadioItem key={o.id} value={String(o.id)}>
              <span className="min-w-0 flex-1 truncate" title={o.label}>
                {o.label}
              </span>
              <span className="ml-2 shrink-0 font-mono text-[10.5px] tabular-nums text-ink-3">
                {o.serial}
              </span>
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

export function UsageLogTable({
  records,
  geoMap,
  isLoading,
  isError = false,
  accountFilter,
  ipFilter,
  modelFilter,
}: {
  records: UsageRecord[]
  geoMap: Map<string, GeoInfo | null>
  isLoading: boolean
  isError?: boolean
  accountFilter?: AccountFilter
  ipFilter?: TextFilter
  modelFilter?: ModelFilter
}) {
  const { t } = useTranslation()
  const [selected, setSelected] = useState<UsageRecord | null>(null)
  const selectedGeo = selected?.clientIp ? geoMap.get(selected.clientIp) : undefined

  return (
    <>
      <table className="w-full border-separate border-spacing-0">
        <thead>
          <tr>
            {LOG_COLS.map((col) => {
              if (col.labelKey === 'common.colAccount' && accountFilter) {
                return (
                  <th key={col.labelKey} className={TH_BASE}>
                    <AccountHeaderDropdown {...accountFilter} />
                  </th>
                )
              }
              if (col.labelKey === 'common.colIp' && ipFilter) {
                return (
                  <th key={col.labelKey} className={TH_BASE}>
                    <TextHeaderDropdown kind="ip" {...ipFilter} />
                  </th>
                )
              }
              if (col.labelKey === 'common.colModel' && modelFilter) {
                return (
                  <th key={col.labelKey} className={TH_BASE}>
                    <TextHeaderDropdown kind="model" {...modelFilter} />
                  </th>
                )
              }
              return (
                <th key={col.labelKey} className={`${TH_BASE} ${col.num ? 'text-right' : ''}`}>
                  {t(col.labelKey)}
                </th>
              )
            })}
          </tr>
        </thead>
        <tbody className="[&_tr:last-child>td]:border-b-0">
          {records.length === 0 ? (
            <tr>
              <td colSpan={LOG_COLS.length} className="px-3 py-14">
                <div className="flex flex-col items-center gap-2.5 text-ink-3">
                  {isLoading && !isError ? (
                    <Loader2 className="size-6 animate-spin" aria-hidden="true" />
                  ) : (
                    <SearchX className="size-6" aria-hidden="true" />
                  )}
                  <span className="text-[12.5px]">
                    {isError ? t('common.loadFailed') : isLoading ? t('common.loading') : t('common.noRecords')}
                  </span>
                </div>
              </td>
            </tr>
          ) : (
            /* records are returned newest-first by the API */
            records.map((record, idx) => {
              const geo = record.clientIp ? geoMap.get(record.clientIp) : undefined
              const locality = geo?.city || geo?.regionName
              const hitRate = cacheHitRate(record)
              // 失败 / 客户端取消不计费，费用与 credits 列显示占位符而非 $0.0000
              const billed = record.outcome == null
              const openDetail = () => setSelected(record)
              return (
                <tr
                  key={`${record.createdAt}-${record.model}-${idx}`}
                  className={`${ROW_HOVER} cursor-pointer focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-brand`}
                  tabIndex={0}
                  role="button"
                  aria-label={t('usageLogDetail.openRowAria', { model: record.model })}
                  onClick={openDetail}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' || e.key === ' ') {
                      e.preventDefault()
                      openDetail()
                    }
                  }}
                >
                  <td className={CELL}>
                    <LogTime iso={record.createdAt} />
                  </td>
                  <td className={`${CELL} whitespace-nowrap text-[11.5px] text-ink-2`}>
                    {record.clientIp ? (
                      <span title={record.clientIp} className="flex flex-col items-start">
                        <span className="font-mono">{geo?.displayIp ?? record.clientIp}</span>
                        {geo?.country && (
                          <span className="text-ink-3">
                            {locality ? `${geo.country}·${locality}` : geo.country}
                          </span>
                        )}
                      </span>
                    ) : (
                      <span className="text-ink-3">—</span>
                    )}
                  </td>
                  <td
                    className={`${CELL} max-w-[132px] truncate text-[11.5px] text-ink-2`}
                    title={record.credentialLabel}
                  >
                    {record.credentialLabel ?? <span className="text-ink-3">—</span>}
                    {record.userAgent && (
                      <span
                        className="mt-px block whitespace-normal break-words font-mono text-[10px] leading-tight text-ink-3"
                        title={record.userAgent}
                      >
                        {record.userAgent}
                      </span>
                    )}
                  </td>
                  <td className={`${CELL} text-[11.5px]`}>
                    <div className="flex flex-col items-start gap-px">
                      <span className={`font-mono ${getModelColor(record.model)}`}>{record.model}</span>
                      {(record.isStream != null || record.effort || record.protocol) && (
                        <div className="flex items-center gap-1">
                          {record.protocol && (
                            <span
                              className={`${BADGE_CLS} py-px leading-tight ${PROTOCOL_TONE[record.protocol]}`}
                            >
                              {record.protocol === 'openai'
                                ? t('common.protocolOpenai')
                                : t('common.protocolAnthropic')}
                            </span>
                          )}
                          {record.isStream != null && (
                            <span
                              className={`${BADGE_CLS} py-px leading-tight ${
                                record.isStream ? 'bg-brand-soft text-brand' : 'bg-surface-3 text-ink-2'
                              }`}
                            >
                              {record.isStream ? t('common.streamBadge') : t('common.nonStreamBadge')}
                            </span>
                          )}
                          {record.effort && (
                            <span
                              className="rounded bg-warn-soft px-1 py-px font-mono text-[10px] leading-tight text-warn"
                              title={`effort: ${record.effort}`}
                            >
                              {record.effort}
                            </span>
                          )}
                        </div>
                      )}
                    </div>
                  </td>
                  <td className={`${CELL} whitespace-nowrap text-[11px]`}>
                    <OutcomeCell record={record} />
                  </td>
                  <td className={`${CELL} whitespace-nowrap text-[11px] text-ink-2`}>
                    <div className="flex flex-col gap-px">
                      <span>
                        {t('common.inputTokensLabel')}
                        <span className="font-mono tabular-nums">
                          {formatTokenCount(Math.max(0, record.inputTokens - (record.cacheReadInputTokens ?? 0)))}
                        </span>
                      </span>
                      <span className={(record.thinkingTokenCount ?? 0) > 0 ? 'flex items-center gap-1.5' : undefined}>
                        <span>
                          {t('common.outputTokensLabel')}
                          <span className="font-mono tabular-nums">{formatTokenCount(record.outputTokens)}</span>
                        </span>
                        {record.thinkingTokenCount != null && record.thinkingTokenCount > 0 && (
                          <span
                            className="inline-flex items-center gap-0.5 rounded-full bg-warn-soft px-1.5 py-px font-mono text-[10px] font-semibold tabular-nums text-warn"
                            title={t('common.thinkingBadge')}
                          >
                            <span className="sr-only">{t('common.thinkingLabel')}</span>
                            <Brain className="size-3" aria-hidden="true" />
                            <span>{formatTokenCount(record.thinkingTokenCount)}</span>
                          </span>
                        )}
                      </span>
                      <span className="text-ok">
                        {t('common.cacheReadLabel')}
                        <span className="font-mono tabular-nums">
                          {formatTokenCount(record.cacheReadInputTokens ?? 0)}
                        </span>
                        {SHOW_CACHE_HIT_RATE && hitRate != null && (
                          <span
                            className="ml-1.5 inline-flex items-center gap-0.5 rounded-full bg-brand-soft px-1.5 py-px align-middle font-mono text-[10px] font-semibold tabular-nums text-brand"
                            title={t('common.cacheHitRateTitle', { rate: hitRate.toFixed(1) })}
                          >
                            <DatabaseZap className="size-3" aria-hidden="true" />
                            {Math.round(hitRate)}%
                          </span>
                        )}
                      </span>
                      <span className="font-medium text-ink">
                        {t('common.totalInputLabel')}
                        <span className="font-mono tabular-nums">{formatTokenCount(record.inputTokens)}</span>
                      </span>
                    </div>
                  </td>
                  <td className={`${CELL} whitespace-nowrap text-[11px]`}>
                    <DurationCell record={record} />
                  </td>
                  <td className={`${CELL} text-right font-mono text-[12px] font-medium tabular-nums text-warn`}>
                    {billed ? formatCost(record.estimatedCost) : <span className="text-ink-3">—</span>}
                  </td>
                  <td className={`${CELL} text-right font-mono text-[12px] font-medium tabular-nums text-brand`}>
                    {billed && !record.isCodex ? recordCredits(record).toFixed(4) : <span className="text-ink-3">—</span>}
                  </td>
                </tr>
              )
            })
          )}
        </tbody>
      </table>

      <UsageLogDetailDialog
        record={selected}
        geo={selectedGeo}
        onClose={() => setSelected(null)}
      />
    </>
  )
}
