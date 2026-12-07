// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 创建 API Key 对话框
import { useTranslation } from 'react-i18next'
import { AlertTriangle, Clock, Infinity as InfinityIcon, KeyRound, RefreshCw, Shield } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Field } from '@/components/credential-form-kit'
import {
  DurationUnitSwitch,
  KeyAccountSection,
  KeyNameSection,
  KeyQuotaFields,
  KeySection,
  LimitModeSwitch,
  OutcomeBanner,
  PRESET_TILE_ACTIVE,
  PRESET_TILE_BASE,
  PRESET_TILE_IDLE,
  formatUnitWord,
} from '@/components/api-keys/key-form-shared'
import {
  QUICK_DURATION_OPTIONS,
  parsePositiveQuota,
  sanitizeDurationInput,
  type DurationUnit,
  type LimitMode,
  type QuotaUnit,
} from '@/lib/api-key-form'
import type { BalanceResponse, CredentialStatusItem } from '@/types/api'

interface CreateKeyDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  newName: string
  setNewName: (v: string) => void
  nameConflict: boolean
  newMode: LimitMode
  setNewMode: (v: LimitMode) => void
  newDuration: number | null | ''
  setNewDuration: (v: number | null | '') => void
  newDurationUnit: DurationUnit
  setNewDurationUnit: (v: DurationUnit) => void
  newSpendingLimitInput: string
  setNewSpendingLimitInput: (v: string) => void
  newLimitUnit: QuotaUnit
  setNewLimitUnit: (v: QuotaUnit) => void
  newUnlimited: boolean
  setNewUnlimited: (v: boolean) => void
  newBoundCredentialIds: number[]
  setNewBoundCredentialIds: (ids: number[]) => void
  credentials: CredentialStatusItem[] | undefined
  credentialBalanceMap: Map<number, BalanceResponse>
  createCredDropdownRef: React.RefObject<HTMLDivElement>
  createCredDropdownOpen: boolean
  setCreateCredDropdownOpen: (v: boolean) => void
  credSearchQuery: string
  setCredSearchQuery: (q: string) => void
  unitLabel: (unit: DurationUnit) => string
  handleCreate: () => void
  isCreating: boolean
}

export function CreateKeyDialog({
  open,
  onOpenChange,
  newName,
  setNewName,
  nameConflict,
  newMode,
  setNewMode,
  newDuration,
  setNewDuration,
  newDurationUnit,
  setNewDurationUnit,
  newSpendingLimitInput,
  setNewSpendingLimitInput,
  newLimitUnit,
  setNewLimitUnit,
  newUnlimited,
  setNewUnlimited,
  newBoundCredentialIds,
  setNewBoundCredentialIds,
  credentials,
  credentialBalanceMap,
  createCredDropdownRef,
  createCredDropdownOpen,
  setCreateCredDropdownOpen,
  credSearchQuery,
  setCredSearchQuery,
  unitLabel,
  handleCreate,
  isCreating,
}: CreateKeyDialogProps) {
  const { t } = useTranslation()

  const isDurationValid =
    newMode !== 'date' ||
    newDuration === null ||
    (typeof newDuration === 'number' && Number.isFinite(newDuration) && newDuration >= 1)

  const isQuotaValid =
    newMode !== 'quota' || newUnlimited || parsePositiveQuota(newSpendingLimitInput) !== null

  const canSubmit = Boolean(newName.trim()) && !nameConflict && isDurationValid && isQuotaValid && !isCreating

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault()
    if (!canSubmit) return
    handleCreate()
  }

  return (
    <Dialog open={open} onOpenChange={(next) => !isCreating && onOpenChange(next)}>
      <DialogContent
        className="flex max-h-[88vh] flex-col gap-0 overflow-hidden rounded-[14px] p-0 sm:max-w-[540px] sm:p-0"
        onEscapeKeyDown={(e) => {
          if (createCredDropdownOpen) {
            e.preventDefault()
            setCreateCredDropdownOpen(false)
          }
        }}
      >
        <DialogHeader className="shrink-0 border-b-[0.5px] border-hairline px-5 pt-4 pb-3 text-left sm:px-6 sm:pt-4 sm:pb-3.5">
          <div className="flex items-center gap-2.5 pr-6">
            <span className="grid size-[34px] shrink-0 place-items-center rounded-[9px] bg-brand-soft text-brand">
              <KeyRound className="size-4" aria-hidden="true" />
            </span>
            <DialogTitle className="text-[17px] font-semibold tracking-tight text-ink">
              {t('apiKeys.createDialogTitle')}
            </DialogTitle>
          </div>
          <DialogDescription>{t('apiKeys.createDialogDesc')}</DialogDescription>
        </DialogHeader>

        <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col">
          <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-5 py-3.5 [scrollbar-width:none] sm:px-6 [&::-webkit-scrollbar]:hidden">
            <KeyNameSection
              inputId="create-key-name"
              autoFocus
              value={newName}
              onChange={setNewName}
              nameConflict={nameConflict}
              disabled={isCreating}
            />

            <KeySection icon={Shield} title={t('apiKeys.sectionAccessLimits')}>
              <LimitModeSwitch value={newMode} onChange={setNewMode} disabled={isCreating} />

              {newMode === 'date' ? (
                <div className="space-y-2.5">
                  <Field label={t('apiKeys.validityLabel')}>
                    <div
                      role="radiogroup"
                      aria-label={t('apiKeys.validityLabel')}
                      className="grid grid-cols-2 gap-1.5 sm:grid-cols-4"
                    >
                      {QUICK_DURATION_OPTIONS.map((opt) => {
                        const active = newDuration === opt.value && newDurationUnit === opt.unit
                        return (
                          <button
                            key={`${opt.value}-${opt.unit}`}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            disabled={isCreating}
                            onClick={() => {
                              setNewDuration(opt.value)
                              setNewDurationUnit(opt.unit)
                            }}
                            className={`${PRESET_TILE_BASE} ${active ? PRESET_TILE_ACTIVE : PRESET_TILE_IDLE}`}
                          >
                            {opt.value} {unitLabel(opt.unit)}
                          </button>
                        )
                      })}
                      <button
                        type="button"
                        role="radio"
                        aria-checked={newDuration === null}
                        disabled={isCreating}
                        onClick={() => setNewDuration(null)}
                        className={`${PRESET_TILE_BASE} ${
                          newDuration === null ? PRESET_TILE_ACTIVE : PRESET_TILE_IDLE
                        }`}
                      >
                        {t('apiKeys.neverExpires')}
                      </button>
                    </div>

                    {newDuration !== null && (
                      <div className="mt-2.5 flex items-center justify-between gap-3">
                        <span className="shrink-0 text-[11.5px] font-medium text-ink-2">
                          {t('apiKeys.customDurationLabel')}
                        </span>
                        <div className="flex items-center gap-1.5">
                          <div className="w-20 shrink-0">
                            <Input
                              type="text"
                              inputMode="numeric"
                              placeholder={t('apiKeys.customDurationPlaceholder')}
                              value={newDuration}
                              onChange={(e) => setNewDuration(sanitizeDurationInput(e.target.value))}
                              onFocus={(e) => e.target.select()}
                              disabled={isCreating}
                              className="text-center font-mono tabular-nums"
                            />
                          </div>
                          <DurationUnitSwitch
                            value={newDurationUnit}
                            onChange={setNewDurationUnit}
                            disabled={isCreating}
                          />
                        </div>
                      </div>
                    )}
                  </Field>

                  {newDuration === null ? (
                    <OutcomeBanner tone="brand" icon={InfinityIcon}>
                      {t('apiKeys.neverExpiresDetail')}
                    </OutcomeBanner>
                  ) : typeof newDuration === 'number' && newDuration >= 1 ? (
                    <OutcomeBanner tone="brand" icon={Clock}>
                      {t('apiKeys.activatesAfterFirstUseDetail', {
                        value: newDuration,
                        unit: formatUnitWord(newDuration, newDurationUnit, t),
                      })}
                    </OutcomeBanner>
                  ) : (
                    <OutcomeBanner tone="warn" icon={AlertTriangle}>
                      {t('apiKeys.durationInvalidHint')}
                    </OutcomeBanner>
                  )}
                </div>
              ) : (
                <KeyQuotaFields
                  limitUnit={newLimitUnit}
                  onLimitUnitChange={setNewLimitUnit}
                  unlimited={newUnlimited}
                  onUnlimitedChange={setNewUnlimited}
                  limitInput={newSpendingLimitInput}
                  onLimitInputChange={setNewSpendingLimitInput}
                  disabled={isCreating}
                />
              )}
            </KeySection>

            <KeyAccountSection
              credentials={credentials}
              balanceMap={credentialBalanceMap}
              selected={newBoundCredentialIds}
              onChange={setNewBoundCredentialIds}
              dropdownRef={createCredDropdownRef}
              open={createCredDropdownOpen}
              onOpenChange={setCreateCredDropdownOpen}
              searchQuery={credSearchQuery}
              onSearchChange={setCredSearchQuery}
              disabled={isCreating}
            />
          </div>

          <DialogFooter className="shrink-0 border-t-[0.5px] border-hairline bg-panel-foot px-5 py-3 sm:px-6 sm:py-3.5">
            <Button
              type="button"
              variant="outline"
              onClick={() => onOpenChange(false)}
              disabled={isCreating}
            >
              {t('common.cancel')}
            </Button>
            <Button type="submit" disabled={!canSubmit}>
              {isCreating && <RefreshCw className="animate-spin" aria-hidden="true" />}
              {isCreating ? t('apiKeys.creatingButton') : t('apiKeys.createConfirmButton')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
