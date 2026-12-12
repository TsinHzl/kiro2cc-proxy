// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 账号绑定多选选择器（支持搜索昵称/邮箱/编号、一键全选/清空、实时余额展示）
import { useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { Check, ChevronDown, Globe, Search, X } from 'lucide-react'
import type React from 'react'
import { DropdownMenu, DropdownMenuContent, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { accountLabel } from '@/lib/account-state'
import { filterCredentialsForPicker } from '@/lib/api-key-form'
import type { BalanceResponse, CredentialStatusItem } from '@/types/api'

interface CredentialMultiSelectProps {
  credentials: CredentialStatusItem[]
  balanceMap: Map<number, BalanceResponse>
  selected: number[]
  onChange: (ids: number[]) => void
  dropdownRef: React.RefObject<HTMLDivElement>
  open: boolean
  onOpenChange: (open: boolean) => void
  searchQuery: string
  onSearchChange: (q: string) => void
  disabled?: boolean
}

function remainingPctClass(remainingPct: number): string {
  if (remainingPct >= 60) return 'text-ok'
  if (remainingPct >= 25) return 'text-warn'
  return 'text-danger'
}

export function CredentialMultiSelect({
  credentials,
  balanceMap,
  selected,
  onChange,
  dropdownRef,
  open,
  onOpenChange,
  searchQuery,
  onSearchChange,
  disabled = false,
}: CredentialMultiSelectProps) {
  const { t } = useTranslation()
  const searchRef = useRef<HTMLInputElement>(null)
  const filtered = filterCredentialsForPicker(credentials, searchQuery)

  const toggle = (id: number) => {
    onChange(selected.includes(id) ? selected.filter((x) => x !== id) : [...selected, id])
  }

  const handleOpenChange = (next: boolean) => {
    onOpenChange(next)
    if (next) onSearchChange('')
  }

  const allFilteredSelected =
    filtered.length > 0 && filtered.every((cred) => selected.includes(cred.id))

  const handleSelectAllFiltered = () => {
    if (allFilteredSelected) {
      const filteredSet = new Set(filtered.map((c) => c.id))
      onChange(selected.filter((id) => !filteredSet.has(id)))
    } else {
      const next = new Set(selected)
      filtered.forEach((c) => next.add(c.id))
      onChange(Array.from(next))
    }
  }

  return (
    <DropdownMenu open={open} onOpenChange={handleOpenChange}>
      {/* 触发器：底层按钮负责展开/收起，上方芯片与清空按钮独立交互避免按钮嵌套 */}
      <div
        className={`relative flex min-h-[36px] w-full items-center gap-2 rounded-[8px] border-[0.5px] bg-surface bg-control-glass px-2.5 py-1 transition-colors ${
          open ? 'border-brand' : 'border-hairline-2'
        } ${disabled ? 'cursor-not-allowed opacity-50' : ''}`}
      >
        <DropdownMenuTrigger
          disabled={disabled}
          aria-haspopup="dialog"
          aria-label={t('apiKeys.toggleAccountDropdown')}
          className="absolute inset-0 rounded-[8px] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand"
        />

        <div className="pointer-events-none relative z-10 flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
          {selected.length === 0 ? (
            <span className="flex min-w-0 items-center gap-1.5 text-[12px] text-ink-2">
              <Globe className="size-3.5 shrink-0 text-ink-3" aria-hidden="true" />
              <span className="truncate">{t('apiKeys.globalPolicyNoBind')}</span>
            </span>
          ) : (
            selected.map((id) => {
              const cred = credentials.find((c) => c.id === id)
              const label = cred ? accountLabel(cred) : `#${id}`
              return (
                <span
                  key={id}
                  className="pointer-events-auto inline-flex max-w-full items-center gap-1 rounded-[6px] border-[0.5px] border-brand-line bg-brand-soft px-2 py-0.5 text-[11.5px] font-medium text-brand"
                >
                  <span className="max-w-[180px] truncate" title={cred?.email ? `${label} (${cred.email})` : label}>
                    {label}
                  </span>
                  <button
                    type="button"
                    disabled={disabled}
                    aria-label={t('apiKeys.removeBoundAccount', { name: label })}
                    onClick={(e) => {
                      e.stopPropagation()
                      toggle(id)
                    }}
                    className="grid size-3.5 shrink-0 place-items-center rounded-[4px] text-brand transition-colors hover:bg-brand hover:text-brand-fg focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand"
                  >
                    <X className="size-2.5" aria-hidden="true" />
                  </button>
                </span>
              )
            })
          )}
        </div>

        <div className="pointer-events-none relative z-10 flex shrink-0 items-center gap-1">
          {selected.length > 0 && !disabled && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation()
                onChange([])
              }}
              className="pointer-events-auto rounded-[5px] px-1.5 py-0.5 text-[11px] font-medium text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand"
            >
              {t('apiKeys.clearSelection')}
            </button>
          )}
          <ChevronDown
            aria-hidden="true"
            className={`pointer-events-none size-4 text-ink-3 transition-transform duration-150 ${
              open ? 'rotate-180' : ''
            }`}
          />
        </div>
      </div>

      <DropdownMenuContent
        ref={dropdownRef}
        role="dialog"
        align="start"
        collisionPadding={8}
        className="w-[var(--radix-dropdown-menu-trigger-width)] p-0"
        onFocus={(e) => {
          if (e.target === e.currentTarget) searchRef.current?.focus({ preventScroll: true })
        }}
      >
        {/* 保留搜索框和多选按钮的 Tab 导航，不交给菜单快捷键处理。 */}
        <div
          className="flex max-h-[var(--radix-dropdown-menu-content-available-height)] flex-col"
          onKeyDown={(e) => {
            if (e.key === 'Tab') e.stopPropagation()
          }}
        >
          {/* 搜索栏 */}
          <div className="flex items-center gap-2 border-b-[0.5px] border-hairline bg-surface-2 px-2.5 py-1.5">
            <Search className="size-3.5 shrink-0 text-ink-3" aria-hidden="true" />
            <input
              ref={searchRef}
              type="text"
              placeholder={t('apiKeys.searchCredentialPlaceholder')}
              value={searchQuery}
              onChange={(e) => onSearchChange(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') e.preventDefault()
                if (e.key === 'Escape') {
                  e.stopPropagation()
                  onOpenChange(false)
                }
              }}
              className="min-w-0 flex-1 bg-transparent text-[12px] text-ink outline-none placeholder:text-ink-3"
            />
            {searchQuery && (
              <button
                type="button"
                aria-label={t('credentials.searchClear')}
                onClick={() => onSearchChange('')}
                className="grid size-4 shrink-0 place-items-center rounded-full bg-surface-3 text-ink-3 transition-colors hover:text-ink"
              >
                <X className="size-2.5" aria-hidden="true" />
              </button>
            )}
          </div>

          {/* 统计与快捷操作栏 */}
          <div className="flex items-center justify-between gap-2 border-b-[0.5px] border-hairline px-2.5 py-1 text-[11px] text-ink-3">
            <span className="tabular-nums">
              {t('apiKeys.boundCountBadge', { count: selected.length, total: credentials.length })}
            </span>
            <div className="flex items-center gap-2">
              {filtered.length > 0 && (
                <button
                  type="button"
                  onClick={handleSelectAllFiltered}
                  className="font-medium text-brand transition-opacity hover:opacity-80 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand"
                >
                  {allFilteredSelected ? t('apiKeys.clearSelection') : t('apiKeys.selectAllFiltered')}
                </button>
              )}
              <button
                type="button"
                onClick={() => onOpenChange(false)}
                className="font-medium text-ink-2 transition-colors hover:text-ink focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand"
              >
                {t('apiKeys.pickerDone')}
              </button>
            </div>
          </div>

          {/* 账号列表 */}
          <div className="min-h-0 max-h-[196px] divide-y-[0.5px] divide-hairline overflow-y-auto overscroll-contain">
            {filtered.length === 0 ? (
              <div className="px-3 py-5 text-center text-[12px] text-ink-3">
                {t('apiKeys.noMatchingAccounts')}
              </div>
            ) : (
              filtered.map((cred) => {
                const bal = balanceMap.get(cred.id)
                const isSelected = selected.includes(cred.id)
                const label = accountLabel(cred)
                const remainingPct = bal ? Math.max(0, 100 - bal.usagePercentage) : null

                return (
                  <button
                    key={cred.id}
                    type="button"
                    onClick={() => toggle(cred.id)}
                    className={`flex w-full items-center gap-2.5 px-2.5 py-2 text-left transition-colors hover:bg-surface-3 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-brand ${
                      isSelected ? 'bg-brand-soft' : ''
                    }`}
                  >
                    <span
                      aria-hidden="true"
                      className={`grid size-4 shrink-0 place-items-center rounded-[4px] border-[1.5px] transition-colors ${
                        isSelected
                          ? 'border-brand bg-brand text-brand-fg'
                          : 'border-hairline-2 bg-surface'
                      }`}
                    >
                      {isSelected && <Check className="size-2.5" strokeWidth={2.8} />}
                    </span>

                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span className="truncate text-[12px] font-medium text-ink" title={label}>
                          {label}
                        </span>
                        <span className="shrink-0 rounded-[4px] bg-surface-3 px-1 py-px font-mono text-[10px] tabular-nums text-ink-3">
                          #{cred.id}
                        </span>
                        {cred.disabled ? (
                          <span className="shrink-0 rounded-[4px] bg-danger-soft px-1.5 py-px text-[10px] font-semibold text-danger">
                            {cred.disabledReason === 'quota_exceeded'
                              ? t('apiKeys.statusQuotaExceededTag')
                              : t('apiKeys.statusDisabled')}
                          </span>
                        ) : cred.healthStatus === 'unhealthy' || cred.healthStatus === 'degraded' ? (
                          <span className="shrink-0 rounded-[4px] bg-danger-soft px-1.5 py-px text-[10px] font-semibold text-danger">
                            {t('apiKeys.statusErrorTag')}
                          </span>
                        ) : cred.healthStatus === 'warning' ? (
                          <span className="shrink-0 rounded-[4px] bg-warn-soft px-1.5 py-px text-[10px] font-semibold text-warn">
                            {t('apiKeys.statusWarningTag')}
                          </span>
                        ) : null}
                      </div>
                      {cred.nickname && cred.email && (
                        <div className="mt-0.5 truncate text-[10.5px] text-ink-3" title={cred.email}>
                          {cred.email}
                        </div>
                      )}
                    </div>

                    <div className="shrink-0 text-right font-mono tabular-nums">
                      {bal && remainingPct !== null ? (
                        <>
                          <div className="text-[11px] font-medium text-ink-2">
                            {bal.remaining.toFixed(1)}
                            <span className="text-ink-3"> / {bal.usageLimit.toFixed(0)}</span>
                          </div>
                          <div className={`text-[10px] font-semibold ${remainingPctClass(remainingPct)}`}>
                            {t('apiKeys.accountSummaryRemaining', {
                              remaining: `${remainingPct.toFixed(0)}%`,
                            })}
                          </div>
                        </>
                      ) : (
                        <span className="text-[10.5px] text-ink-3">
                          {t('apiKeys.balanceNotLoaded')}
                        </span>
                      )}
                    </div>
                  </button>
                )
              })
            )}
          </div>
        </div>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}
