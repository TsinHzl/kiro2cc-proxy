// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { RotateCcw } from 'lucide-react'
import { Card } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { useCodexResetCredits, useResetCodexCredits } from '@/hooks/use-codex'
import { formatCreditExpiry, isExpiringSoon, sortResetCredits } from '@/lib/codex-reset-credits'
import { extractErrorMessage } from '@/lib/utils'
import type { CodexAccount } from '@/types/codex'

/**
 * 「主动重置额度」区块：展示剩余主动重置次数（含重置券有效期明细）、
 * 触发二次确认后消耗 1 次立即重置额度。
 *
 * 数据口径：`availableCount` 取明细端点权威值，回退账号快照；
 * `applicableCount === 0` 时提示「当前不可应用（账号未触限）」。
 */
export function CodexResetCreditsSection({ account }: { account: CodexAccount }) {
  const { t } = useTranslation()
  const detail = useCodexResetCredits(account.id)
  const reset = useResetCodexCredits()
  const [confirming, setConfirming] = useState(false)
  const [done, setDone] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const count = detail.data?.availableCount ?? account.rateLimitResetCredits ?? 0
  const applicable = detail.data?.applicableCount ?? account.applicableResetCredits ?? null
  const credits = useMemo(() => sortResetCredits(detail.data?.credits), [detail.data?.credits])
  const nowMs = Date.now()

  const handleReset = () => {
    setError(null)
    reset.mutate(account.id, {
      onSuccess: () => {
        setDone(true)
        setConfirming(false)
      },
      onError: (e) => {
        setError(extractErrorMessage(e))
        setConfirming(false)
      },
    })
  }

  return (
    <Card className="space-y-3 p-4">
      <strong className="text-[13px] text-ink">{t('codexResetCredits.resetCreditsTitle')}</strong>
      {error && (
        <div className="text-[11.5px] text-danger" role="alert">
          {error}
        </div>
      )}
      {done && !error && (
        <div className="text-[11.5px] text-ok" role="status">
          {t('codexResetCredits.resetCreditsSuccess')}
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div className="min-w-0">
          <p className="text-[12.5px] font-medium text-ink">
            {t('codexResetCredits.resetCreditsLabel')}
          </p>
          <p className="mt-0.5 text-[11.5px] text-ink-3">
            {t('codexResetCredits.resetCreditsHint')}
          </p>
        </div>
        <div className="flex items-center gap-3">
          <div className="flex flex-col items-end">
            <span className="font-mono text-[20px] font-semibold tabular-nums text-ink">
              {count}
            </span>
            {count > 0 && applicable === 0 && (
              <span className="text-[10.5px] text-ink-3">
                {t('codexResetCredits.resetCreditsNotApplicable')}
              </span>
            )}
          </div>
          {count > 0 &&
            (confirming ? (
              <div className="flex items-center gap-2">
                <Button size="sm" disabled={reset.isPending} onClick={handleReset}>
                  {reset.isPending
                    ? t('common.loading')
                    : t('codexResetCredits.resetCreditsConfirmButton')}
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={reset.isPending}
                  onClick={() => setConfirming(false)}
                >
                  {t('codexResetCredits.resetCreditsCancel')}
                </Button>
              </div>
            ) : (
              <Button
                size="sm"
                variant="outline"
                onClick={() => {
                  setDone(false)
                  setConfirming(true)
                }}
              >
                <RotateCcw aria-hidden="true" />
                {t('codexResetCredits.resetCreditsButton')}
              </Button>
            ))}
        </div>
      </div>
      {confirming && (
        <p className="text-[11.5px] text-warn">
          {t('codexResetCredits.resetCreditsConfirmMessage')}
        </p>
      )}

      {detail.isError ? (
        <p className="border-t-[0.5px] border-hairline pt-3 text-[11px] text-ink-3">
          {t('codexResetCredits.resetCreditsDetailUnavailable')}
        </p>
      ) : credits.length > 0 ? (
        <div className="border-t-[0.5px] border-hairline pt-3">
          <p className="mb-1.5 text-[11px] font-medium text-ink-3">
            {t('codexResetCredits.resetCreditsExpiryTitle')}
          </p>
          <ul className="space-y-1">
            {credits.map((item, index) => {
              const soon = isExpiringSoon(item.expiresAtMs, nowMs)
              return (
                <li
                  key={item.key}
                  className="flex items-center justify-between gap-3 text-[11.5px]"
                >
                  <span className="text-ink-3">
                    {t('codexResetCredits.resetCreditsExpiryItem', { index: index + 1 })}
                  </span>
                  <span
                    className={`font-mono tabular-nums ${soon ? 'font-medium text-warn' : 'text-ink-2'}`}
                  >
                    {t('codexResetCredits.resetCreditsExpiresAt', {
                      time: formatCreditExpiry(item.credit.expiresAt),
                    })}
                  </span>
                </li>
              )
            })}
          </ul>
        </div>
      ) : null}
    </Card>
  )
}
