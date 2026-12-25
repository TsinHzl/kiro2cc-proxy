// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { useDialogReturnFocus } from '@/hooks/use-dialog-return-focus'
import type { GeoInfo } from '@/hooks/use-ip-geo'
import { formatTokenCount } from '@/lib/locale'
import {
  buildUsageCostBreakdown,
  cacheHitRate,
  clientNameFromUserAgent,
  formatCost,
  formatDurationMs,
  formatUsageDetailDate,
  formatUsdFine,
  modelColorClass,
  outputSpeedTokPerSec,
  recordCredits,
} from '@/lib/usage-log-detail'
import type { UsageRecord } from '@/types/api'

export interface UsageLogDetailDialogProps {
  record: UsageRecord | null
  geo: GeoInfo | null | undefined
  onClose: () => void
}

const BADGE_CLS = 'rounded-[4px] border border-transparent px-1 text-[9.5px] font-semibold'

/** 「结果」单元格：完成 / 失败 / 客户端取消（表体与详情弹窗共用，避免循环依赖放在弹窗模块） */
export function OutcomeCell({ record }: { record: UsageRecord }) {
  const { t } = useTranslation()
  if (record.outcome === 'failed') {
    return (
      <div className="flex max-w-[168px] flex-col items-start gap-px">
        <span className={`${BADGE_CLS} bg-danger-soft text-danger`} title={record.errorMessage}>
          {t('common.outcomeFailed')}
        </span>
        {record.errorMessage && (
          <span className="w-full truncate text-[10px] text-ink-3" title={record.errorMessage}>
            {record.errorMessage}
          </span>
        )}
      </div>
    )
  }
  if (record.outcome === 'client_aborted') {
    return (
      <span className={`${BADGE_CLS} bg-surface-3 text-ink-2`}>{t('common.outcomeClientAborted')}</span>
    )
  }
  return <span className={`${BADGE_CLS} bg-ok-soft text-ok`}>{t('common.outcomeCompleted')}</span>
}

function InfoField({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="min-w-0">
      <div className="text-[11px] text-ink-3">{label}</div>
      <div className="mt-0.5 break-all text-[12px] leading-[1.45] text-ink">{children}</div>
    </div>
  )
}

export function UsageLogDetailDialog({ record, geo, onClose }: UsageLogDetailDialogProps) {
  const { t, i18n } = useTranslation()
  const focusProps = useDialogReturnFocus()
  const locale = i18n.language === 'en' ? 'en-US' : 'zh-CN'
  // 关闭动画期间 record 已置空但 Radix 尚未卸载：沿用最后一次非空快照，
  // 避免内容瞬间卸载、面板塌缩成空白磨砂底在屏幕中间闪成白线
  const lastShownRef = useRef<{ record: UsageRecord; geo: GeoInfo | null | undefined } | null>(null)
  if (record !== null) lastShownRef.current = { record, geo }
  const shown = record ?? lastShownRef.current?.record ?? null
  const shownGeo = record !== null ? geo : lastShownRef.current?.geo
  const locality = shownGeo?.city || shownGeo?.regionName

  const breakdown = shown ? buildUsageCostBreakdown(shown, shown.pricing) : null
  const billed = shown ? shown.outcome == null : false
  const credits = shown ? recordCredits(shown) : 0
  // Codex 请求没有 Kiro credits，只展示美元估算；失败 / 取消不计费
  const showCredits = billed && shown?.isCodex !== true
  const creditsText = showCredits ? t('usageLogDetail.creditsValue', { value: credits.toFixed(4) }) : null
  const hitRate = shown ? cacheHitRate(shown) : null
  const speed = shown
    ? outputSpeedTokPerSec(shown.outputTokens, shown.durationMs, shown.firstTokenMs)
    : null
  const clientName = clientNameFromUserAgent(shown?.userAgent)
  const protocolLabel = shown?.protocol
    ? t(shown.protocol === 'openai' ? 'common.protocolOpenai' : 'common.protocolAnthropic')
    : '—'
  const apiKeyLabel = shown
    ? shown.apiKeyMasked
      ? `${shown.apiKeyName ?? ''}${shown.apiKeyName ? ' · ' : ''}${shown.apiKeyMasked}`
      : shown.apiKeyName || (shown.apiKeyId === 0 ? t('usageDetail.mainKey') : '—')
    : '—'

  return (
    <Dialog
      open={record !== null}
      onOpenChange={(next) => {
        if (!next) onClose()
      }}
    >
      <DialogContent
        {...focusProps}
        className="credential-dialog flex max-h-[90vh] flex-col gap-0 overflow-hidden rounded-2xl border-transparent bg-glass-pop p-0 sm:max-w-[620px] sm:p-0"
      >
        {shown && (
          <div className="min-h-0 flex-1 overflow-y-auto px-5 pb-5 pt-4">
            <DialogTitle className="truncate pr-8 text-[15px] font-semibold tracking-tight text-ink">
              <span className={`font-mono ${modelColorClass(shown.model)}`}>{shown.model}</span>
              {shown.isStream != null && (
                <span
                  className={`ml-2 align-middle ${BADGE_CLS} ${
                    shown.isStream ? 'bg-brand-soft text-brand' : 'bg-surface-3 text-ink-2'
                  }`}
                >
                  {shown.isStream ? t('common.streamBadge') : t('common.nonStreamBadge')}
                </span>
              )}
            </DialogTitle>
            <div className="mt-1.5 flex flex-wrap items-center gap-2 text-[11.5px] text-ink-3">
              <OutcomeCell record={shown} />
              <span className="font-mono tabular-nums">
                {formatUsageDetailDate(shown.createdAt, locale)}
              </span>
            </div>

            {/* 四项概要 */}
            <div className="mt-3.5 grid grid-cols-2 gap-2 sm:grid-cols-4">
              <div className="rounded-xl bg-surface-2 px-3 py-2.5">
                <div className="text-[11px] text-ink-3">{t('usageLogDetail.summaryInput')}</div>
                <div className="mt-1 font-mono text-[14px] font-semibold tabular-nums text-ink">
                  {formatTokenCount(shown.inputTokens)}
                </div>
                {(shown.cacheReadInputTokens ?? 0) > 0 && (
                  <div className="mt-0.5 truncate text-[10.5px] text-ink-3">
                    {t('usageLogDetail.summaryCacheRead', {
                      tokens: formatTokenCount(shown.cacheReadInputTokens ?? 0),
                    })}
                  </div>
                )}
              </div>
              <div className="rounded-xl bg-surface-2 px-3 py-2.5">
                <div className="text-[11px] text-ink-3">{t('usageLogDetail.summaryOutput')}</div>
                <div className="mt-1 font-mono text-[14px] font-semibold tabular-nums text-ink">
                  {formatTokenCount(shown.outputTokens)}
                </div>
              </div>
              <div className="rounded-xl bg-surface-2 px-3 py-2.5">
                <div className="text-[11px] text-ink-3">{t('usageLogDetail.summaryDuration')}</div>
                <div className="mt-1 font-mono text-[14px] font-semibold tabular-nums text-ink">
                  {shown.durationMs != null ? formatDurationMs(shown.durationMs) : '—'}
                </div>
              </div>
              <div className="rounded-xl bg-surface-2 px-3 py-2.5">
                <div className="text-[11px] text-ink-3">{t('usageLogDetail.summaryCost')}</div>
                <div className="mt-1 font-mono text-[14px] font-semibold tabular-nums text-ink">
                  {creditsText ?? (billed && breakdown?.totalCost != null ? formatCost(breakdown.totalCost) : '—')}
                </div>
              </div>
            </div>

            {/* 费用明细 */}
            <div className="mt-4 text-[11px] font-medium text-ink-2">
              {t('usageLogDetail.costBreakdown')}
            </div>
            <div className="mt-1.5 overflow-hidden rounded-xl border-[0.5px] border-hairline">
              <table className="w-full border-separate border-spacing-0">
                <thead>
                  <tr className="bg-surface-2 text-[11px] text-ink-3">
                    <th className="px-3 py-2 text-left font-medium">{t('usageLogDetail.colItem')}</th>
                    <th className="px-3 py-2 text-right font-medium">{t('usageLogDetail.colTokens')}</th>
                    <th className="px-3 py-2 text-right font-medium">{t('usageLogDetail.colAmount')}</th>
                  </tr>
                </thead>
                <tbody>
                  {breakdown?.rows.map((row) => (
                    <tr key={row.key} className="text-[12px] text-ink">
                      <td className="border-t-[0.5px] border-hairline px-3 py-2">
                        {t(`usageLogDetail.item_${row.key}`)}
                      </td>
                      <td className="border-t-[0.5px] border-hairline px-3 py-2 text-right font-mono tabular-nums text-ink-2">
                        {formatTokenCount(row.tokens)}
                      </td>
                      <td className="border-t-[0.5px] border-hairline px-3 py-2 text-right font-mono tabular-nums text-ink-2">
                        {row.cost != null ? formatUsdFine(row.cost) : '—'}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            {breakdown && (
              <div className="mt-1.5 flex flex-wrap items-baseline justify-between gap-2 text-[11.5px] text-ink-2">
                <span>
                  {breakdown.totalCost != null
                    ? t('usageLogDetail.estimatedCostHint')
                    : t('usageLogDetail.noPricingHint')}
                </span>
                <span className="font-mono tabular-nums text-ink">
                  {billed && breakdown.totalCost != null && formatCost(breakdown.totalCost)}
                  {billed && breakdown.totalCost != null && creditsText && ' · '}
                  {creditsText ?? (billed && breakdown.totalCost != null ? null : '—')}
                </span>
              </div>
            )}

            {/* 请求信息 */}
            <div className="mt-4 text-[11px] font-medium text-ink-2">
              {t('usageLogDetail.requestInfo')}
            </div>
            <div className="mt-2 grid grid-cols-1 gap-x-6 gap-y-2.5 sm:grid-cols-2">
              <InfoField label={t('usageLogDetail.fieldApiKey')}>{apiKeyLabel}</InfoField>
              <InfoField label={t('usageLogDetail.fieldProtocol')}>{protocolLabel}</InfoField>
              <InfoField label={t('usageLogDetail.fieldEffort')}>{shown.effort || '—'}</InfoField>
              <InfoField label={t('usageLogDetail.fieldAccount')}>
                {shown.credentialLabel || '—'}
              </InfoField>
              <InfoField label={t('usageLogDetail.fieldClient')}>
                {clientName ? `${clientName} · ${shown.userAgent ?? ''}` : shown.userAgent || '—'}
              </InfoField>
              <InfoField label={t('usageLogDetail.fieldFirstToken')}>
                {shown.firstTokenMs != null ? formatDurationMs(shown.firstTokenMs) : '—'}
              </InfoField>
              <InfoField label={t('usageLogDetail.fieldSpeed')}>
                {speed != null ? `${speed.toFixed(1)} tok/s` : '—'}
              </InfoField>
              <InfoField label={t('usageLogDetail.fieldCacheHit')}>
                {hitRate != null ? `${hitRate.toFixed(1)}%` : '—'}
              </InfoField>
              <InfoField label={t('usageLogDetail.fieldIp')}>
                {shown.clientIp ? (
                  <span className="font-mono">
                    {shownGeo?.displayIp ?? shown.clientIp}
                    {shownGeo?.country
                      ? ` · ${locality ? `${shownGeo.country}·${locality}` : shownGeo.country}`
                      : ''}
                  </span>
                ) : (
                  '—'
                )}
              </InfoField>
              <InfoField label={t('usageLogDetail.fieldUserAgent')}>
                <span className="font-mono text-[11.5px]">{shown.userAgent || '—'}</span>
              </InfoField>
            </div>
          </div>
        )}
      </DialogContent>
    </Dialog>
  )
}
