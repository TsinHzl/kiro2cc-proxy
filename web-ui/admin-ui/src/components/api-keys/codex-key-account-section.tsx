// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 关闭 Codex 或账号已删除时，保留解除已有绑定的入口。
import { useTranslation } from 'react-i18next'
import { Check } from 'lucide-react'
import { Field } from '@/components/credential-form-kit'
import { Button } from '@/components/ui/button'
import { useCodexAccounts, useCodexEnabled } from '@/hooks/use-codex'
import { codexLabel, codexStatusVisual, planLabel, planTone } from '@/lib/codex'

export function CodexKeyAccountSection({
  selected,
  onChange,
  disabled,
}: {
  selected: number[]
  onChange: (ids: number[]) => void
  disabled?: boolean
}) {
  const { t } = useTranslation()
  const { data: enabled } = useCodexEnabled()
  const on = enabled?.enabled === true
  const { data } = useCodexAccounts(on)
  const accounts = on ? (data?.accounts ?? []) : []
  if (accounts.length === 0 && selected.length === 0) return null

  const toggle = (id: number) =>
    onChange(selected.includes(id) ? selected.filter((x) => x !== id) : [...selected, id])

  return (
    <section aria-label={t('apiKeys.sectionCodexBinding')}>
      <Field label={t('apiKeys.codexBoundAccountsLabel')} hint={t('apiKeys.codexBindHint')}>
        {selected.length > 0 && (
          <div className="mb-2 flex flex-wrap items-center gap-2 text-[12px] text-ink-2">
            <span className="break-all">{selected.map(id => `#${id}`).join(', ')}</span>
            <Button type="button" size="sm" variant="ghost" disabled={disabled} onClick={() => onChange([])}>
              {t('apiKeys.clearSelection')}
            </Button>
          </div>
        )}
        <div
          hidden={accounts.length === 0}
          className={`max-h-[196px] divide-y-[0.5px] divide-hairline overflow-y-auto overscroll-contain rounded-[8px] border-[0.5px] border-hairline-2 bg-surface ${
            disabled ? 'cursor-not-allowed opacity-50' : ''
          }`}
        >
          {accounts.map((account) => {
            const isSelected = selected.includes(account.id)
            const visual = codexStatusVisual(account.status)
            return (
              <button
                key={account.id}
                type="button"
                disabled={disabled}
                aria-pressed={isSelected}
                onClick={() => toggle(account.id)}
                className={`flex w-full items-center gap-2.5 px-2.5 py-2 text-left transition-colors hover:bg-surface-3 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-brand ${
                  isSelected ? 'bg-brand-soft' : ''
                }`}
              >
                <span
                  aria-hidden="true"
                  className={`grid size-4 shrink-0 place-items-center rounded-[4px] border-[1.5px] transition-colors ${
                    isSelected ? 'border-brand bg-brand text-brand-fg' : 'border-hairline-2 bg-surface'
                  }`}
                >
                  {isSelected && <Check className="size-2.5" strokeWidth={2.8} />}
                </span>
                <span className="min-w-0 flex-1 truncate text-[12px] font-medium text-ink" title={codexLabel(account)}>
                  {codexLabel(account)}
                </span>
                <span className="shrink-0 rounded-[4px] bg-surface-3 px-1 py-px font-mono text-[10px] tabular-nums text-ink-3">
                  #{account.id}
                </span>
                {account.planType && (
                  <span className={`shrink-0 rounded-[4px] px-1.5 py-px text-[10px] font-semibold ${planTone(account.planType)}`}>
                    {planLabel(account.planType)}
                  </span>
                )}
                {account.status !== 'active' && (
                  <span className={`shrink-0 rounded-[4px] px-1.5 py-px text-[10px] font-semibold ${visual.tagClass}`}>
                    {t(visual.labelKey)}
                  </span>
                )}
              </button>
            )
          })}
        </div>
      </Field>
    </section>
  )
}
