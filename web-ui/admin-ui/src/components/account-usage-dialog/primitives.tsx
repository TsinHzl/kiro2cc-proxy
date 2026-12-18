// Copyright (c) 2026 Harllan He. Licensed under MIT.
import type { ReactNode } from 'react'
import { formatCompactToken, formatTokenCount } from '@/lib/locale'
import type { QualityTone } from '@/lib/account-usage'

/** 卡片内单行指标 */
export function SignalRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-center justify-between gap-3">
      <span className="truncate text-[12px] text-ink-2">{label}</span>
      <span className="shrink-0 font-mono text-[12.5px] font-semibold tabular-nums text-ink">{value}</span>
    </div>
  )
}

/** 紧凑指标卡（带图标与标签） */
export function CompactMetric({
  icon,
  label,
  value,
  detail,
}: {
  icon: ReactNode
  label: string
  value: string
  detail?: string
}) {
  return (
    <div className="rounded-xl border border-transparent bg-surface-2 px-3.5 py-3">
      <div className="mb-1.5 flex items-center gap-1.5 text-ink-3">
        <span className="[&>svg]:size-[13px]">{icon}</span>
        <span className="truncate text-[11px] font-medium">{label}</span>
      </div>
      <div className="truncate font-mono text-[18px] font-semibold leading-tight tabular-nums text-ink" title={value}>
        {value}
      </div>
      {detail && (
        <div className="mt-1 truncate text-[11px] text-ink-3" title={detail}>
          {detail}
        </div>
      )}
    </div>
  )
}

/** 摘要条（最高 Credits 日 / 最高请求日 / 最高模型） */
export function HighlightStrip({ label, value, detail }: { label: string; value: string; detail: string }) {
  return (
    <div className="rounded-xl border border-transparent bg-surface-2 px-3.5 py-3">
      <div className="text-[10.5px] font-semibold uppercase tracking-[.07em] text-ink-3">{label}</div>
      <div className="mt-1.5 truncate text-[15px] font-semibold text-ink" title={value}>{value}</div>
      <div className="mt-1 truncate text-[11.5px] text-ink-3" title={detail}>{detail}</div>
    </div>
  )
}

/** 进度条行（模型分布 / 按 Key 分解共用） */
export function DistributionRow({
  label,
  badge,
  valueText,
  detailText,
  percent,
}: {
  label: string
  badge?: string | null
  valueText: string
  detailText: string
  percent: number
}) {
  return (
    <div className="rounded-xl border border-transparent bg-surface-2 px-3 py-2.5">
      <div className="mb-1.5 flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <span className="truncate text-[12.5px] font-medium text-ink" title={label}>{label}</span>
          {badge && (
            <span className="shrink-0 rounded-[4px] bg-surface-3 px-1.5 py-px font-mono text-[10px] text-ink-3">
              {badge}
            </span>
          )}
        </div>
        <span className="shrink-0 font-mono text-[11.5px] tabular-nums text-ink-3">{percent.toFixed(1)}%</span>
      </div>
      <div className="h-[5px] overflow-hidden rounded-full bg-track">
        <div
          className="h-full rounded-full bg-brand transition-all duration-300"
          style={{ width: `${Math.min(100, Math.max(0, percent))}%` }}
        />
      </div>
      <div className="mt-1.5 flex items-center justify-between gap-2 text-[11px] text-ink-3">
        <span className="shrink-0 font-mono font-semibold tabular-nums text-ink-2">{valueText}</span>
        <span className="truncate text-right">{detailText}</span>
      </div>
    </div>
  )
}

/** Token 构成进度条（带 progressbar 语义） */
export function TokenBar({ label, value, total }: { label: string; value: number; total: number }) {
  const percent = total > 0 ? Math.min(100, Math.max(0, (value / total) * 100)) : 0
  return (
    <div>
      <div className="mb-1 flex items-center justify-between gap-2 text-[12px]">
        <span className="text-ink-2">{label}</span>
        <span className="font-mono font-semibold tabular-nums text-ink" title={formatTokenCount(value)}>
          {formatCompactToken(value)}
        </span>
      </div>
      <div
        role="progressbar"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(percent)}
        className="h-[6px] overflow-hidden rounded-full bg-track"
      >
        <div className="h-full rounded-full bg-brand" style={{ width: `${percent}%` }} />
      </div>
    </div>
  )
}

const TONE_CLASS: Record<QualityTone, { box: string; value: string; icon: string }> = {
  ok: { box: 'bg-ok-soft', value: 'text-ok', icon: 'bg-ok-soft text-ok' },
  warn: { box: 'bg-warn-soft', value: 'text-warn', icon: 'bg-warn-soft text-warn' },
  danger: { box: 'bg-danger-soft', value: 'text-danger', icon: 'bg-danger-soft text-danger' },
  neutral: { box: 'bg-surface-2', value: 'text-ink', icon: 'bg-surface-3 text-ink-3' },
}

export interface QualityCardProps {
  icon: ReactNode
  label: string
  value: string
  detail: string
  tone: QualityTone
}

/** 质量指标卡片（档位着色） */
export function QualityCard({ icon, label, value, detail, tone }: QualityCardProps) {
  const cls = TONE_CLASS[tone]
  return (
    <div className={`rounded-xl border border-transparent px-3.5 py-3 ${cls.box}`}>
      <div className="mb-2 flex items-center justify-between gap-2">
        <span className={`grid size-7 place-items-center rounded-[7px] [&>svg]:size-[14px] ${cls.icon}`}>
          {icon}
        </span>
        <span className="truncate text-[11px] font-medium text-ink-2">{label}</span>
      </div>
      <div className={`truncate font-mono text-[20px] font-semibold leading-tight tabular-nums ${cls.value}`}>
        {value}
      </div>
      <div className="mt-1 truncate text-[11px] text-ink-3" title={detail}>{detail}</div>
    </div>
  )
}
