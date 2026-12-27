// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 「按模型分组」可折叠面板：使用日志页、单日明细页、账号详情页共用，数据来自后端全量聚合。
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ChevronDown } from 'lucide-react'
import { CELL, PANEL, ROW_HOVER, TH_BASE, TableScroll } from '@/components/table-kit'
import { formatCost, getModelColor } from '@/components/usage-log-table'
import { useUsageByModel } from '@/hooks/use-credentials'
import { formatCompactToken, formatTokenCount, localeTag } from '@/lib/locale'
import type { UsageLogFilter } from '@/types/api'

/** 逐模型用量表头：模型 + 5 个右对齐数值列 */
const MODEL_COLS: { labelKey: string; num?: boolean }[] = [
  { labelKey: 'common.colModel' },
  { labelKey: 'apiKeys.colRequests', num: true },
  { labelKey: 'apiKeys.colRequestShare', num: true },
  { labelKey: 'apiKeys.colInputTokens', num: true },
  { labelKey: 'apiKeys.colOutputTokens', num: true },
  { labelKey: 'common.colCost', num: true },
  { labelKey: 'apiKeys.colCredits', num: true },
]

/** 按模型分组折叠偏好：模块级可变引用，跨实例/跨重挂共享（仅 UI 偏好，非业务数据） */
const modelAggOpenRef = { current: true }

export function ModelAggPanel({
  from,
  to,
  filter,
}: {
  from?: string
  to?: string
  filter?: UsageLogFilter
}) {
  const { t } = useTranslation()
  // 折叠偏好为模块级全局（会话内所有实例共享）：切换侧栏 tab / 切换日期范围导致
  // 宿主组件卸载重挂后，折叠态不丢失；默认展开
  const [open, setOpen] = useState(modelAggOpenRef.current)
  const bodyId = useId()

  const toggle = () => {
    modelAggOpenRef.current = !open
    setOpen(modelAggOpenRef.current)
  }

  const { data, isError } = useUsageByModel(from, to, filter)
  if (isError && !data) {
    return <div className="mt-[15px] text-[12px] text-ink-3">{t('common.loadFailed')}</div>
  }
  if (!data || data.length === 0) return null
  const totalRequests = data.reduce((sum, m) => sum + m.requests, 0)

  return (
    <div className="mt-[15px]">
      {/* 仅箭头 + 文字可点击折叠（外层 flex 让按钮收缩到内容宽度）；保留 panel-title 视觉 */}
      <div className="mb-[7px] flex">
        <button
          type="button"
          onClick={toggle}
          aria-expanded={open}
          aria-controls={bodyId}
          className="flex items-center gap-[5px] text-left text-[10.5px] font-semibold uppercase tracking-[.07em] text-ink-3 transition-colors hover:text-ink focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
        >
          <ChevronDown
            className={`size-[13px] flex-none transition-transform ${open ? '' : '-rotate-90'}`}
            strokeWidth={1.8}
            aria-hidden="true"
          />
          {t('credentials.groupByModel')}
        </button>
      </div>
      {open && (
        <section id={bodyId} aria-label={t('credentials.groupByModel')} className={PANEL}>
          <TableScroll className="max-h-[42vh] overflow-y-auto">
            <table className="w-full border-separate border-spacing-0">
              <thead>
                <tr>
                  {MODEL_COLS.map((col) => (
                    <th key={col.labelKey} className={`${TH_BASE} ${col.num ? 'text-right' : ''}`}>
                      {t(col.labelKey)}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody className="[&_tr:last-child>td]:border-b-0">
                {data.map((m) => {
                  const share = totalRequests > 0 ? (m.requests / totalRequests) * 100 : 0
                  return (
                  <tr key={m.model} className={ROW_HOVER}>
                    <td className={CELL}>
                      <span className={`font-mono text-[12px] ${getModelColor(m.model)}`}>{m.model}</span>
                    </td>
                    <td className={`${CELL} text-right font-mono text-[12px] font-semibold tabular-nums text-ink`}>
                      {m.requests.toLocaleString(localeTag())}
                    </td>
                    <td className={`${CELL} text-right font-mono text-[12px] tabular-nums text-ink-2`}>
                      {Number(share.toFixed(2))}%
                    </td>
                    {/* 紧凑缩写避免超长数字撑高行高；完整值挂在 title 上，悬停可查 */}
                    <td
                      className={`${CELL} text-right font-mono text-[12px] tabular-nums text-ink-2`}
                      title={formatTokenCount(m.inputTokens)}
                    >
                      {formatCompactToken(m.inputTokens)}
                    </td>
                    <td
                      className={`${CELL} text-right font-mono text-[12px] tabular-nums text-ink-2`}
                      title={formatTokenCount(m.outputTokens)}
                    >
                      {formatCompactToken(m.outputTokens)}
                    </td>
                    <td className={`${CELL} text-right font-mono text-[12px] font-medium tabular-nums text-warn`}>
                      {formatCost(m.cost)}
                    </td>
                    <td className={`${CELL} text-right font-mono text-[12px] font-medium tabular-nums text-brand`}>
                      {m.kiroCredits === null ? <span className="text-ink-3">—</span> : m.kiroCredits.toFixed(4)}
                    </td>
                  </tr>
                  )
                })}
              </tbody>
            </table>
          </TableScroll>
        </section>
      )}
    </div>
  )
}
