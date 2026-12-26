// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 编辑 API Key 对话框
import { useTranslation } from 'react-i18next'
import {
  AlertTriangle,
  CalendarClock,
  Clock,
  Infinity as InfinityIcon,
  Pencil,
  RefreshCw,
  RotateCcw,
} from 'lucide-react'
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
import { STATUS_VISUAL, TAG_BASE, type KeyStatus } from '@/components/api-key-row'
import {
  DurationUnitSwitch,
  KeyAccountSection,
  KeyNameSection,
  KeyQuotaFields,
  KEY_FORM_BODY,
  KEY_FORM_HEADER,
  KEY_FORM_ICON,
  LimitModeSwitch,
  OutcomeBanner,
  PRESET_TILE_ACTIVE,
  PRESET_TILE_BASE,
  PRESET_TILE_IDLE,
} from '@/components/api-keys/key-form-shared'
import {
  QUICK_DURATION_OPTIONS,
  computeEditedExpiryPreview,
  formatMaskedApiKey,
  getRemainingBreakdown,
  parsePositiveQuota,
  sanitizeDurationInput,
  type DurationUnit,
  type LimitMode,
  type QuotaUnit,
} from '@/lib/api-key-form'
import { CodexKeyAccountSection } from '@/components/api-keys/codex-key-account-section'
import type { ApiKeyItem, BalanceResponse, CredentialStatusItem, UsageSummary } from '@/types/api'

interface EditKeyDialogProps {
  editingKey: ApiKeyItem | null
  setEditingKey: (key: ApiKeyItem | null) => void
  editName: string
  setEditName: (v: string) => void
  nameConflict: boolean
  editMode: LimitMode
  setEditMode: (v: LimitMode) => void
  editDuration: number | null | ''
  setEditDuration: (v: number | null | '') => void
  editExpiryDirty: boolean
  /** 用户是否主动改过有效期；未改过时不提交 durationDays/expiresAt，避免旧版固定到期 Key 被静默清除 */
  setEditExpiryDirty: (v: boolean) => void
  onResetExpiry: () => void
  editDurationUnit: DurationUnit
  setEditDurationUnit: (v: DurationUnit) => void
  editBoundCredentialIds: number[]
  setEditBoundCredentialIds: (ids: number[]) => void
  editBoundCodexIds: number[]
  setEditBoundCodexIds: (ids: number[]) => void
  editSpendingLimitInput: string
  setEditSpendingLimitInput: (v: string) => void
  editLimitUnit: QuotaUnit
  setEditLimitUnit: (v: QuotaUnit) => void
  editUnlimited: boolean
  setEditUnlimited: (v: boolean) => void
  editingUsage?: UsageSummary
  credentials: CredentialStatusItem[] | undefined
  credentialBalanceMap: Map<number, BalanceResponse>
  editCredDropdownRef: React.RefObject<HTMLDivElement>
  editCredDropdownOpen: boolean
  setEditCredDropdownOpen: (v: boolean) => void
  credSearchQuery: string
  setCredSearchQuery: (q: string) => void
  unitLabel: (unit: DurationUnit) => string
  formatDate: (dateStr: string) => string
  getKeyStatus: (key: ApiKeyItem) => KeyStatus
  handleUpdate: () => void
  isUpdating: boolean
}

export function EditKeyDialog({
  editingKey,
  setEditingKey,
  editName,
  setEditName,
  nameConflict,
  editMode,
  setEditMode,
  editDuration,
  setEditDuration,
  editExpiryDirty,
  setEditExpiryDirty,
  onResetExpiry,
  editDurationUnit,
  setEditDurationUnit,
  editBoundCredentialIds,
  setEditBoundCredentialIds,
  editBoundCodexIds,
  setEditBoundCodexIds,
  editSpendingLimitInput,
  setEditSpendingLimitInput,
  editLimitUnit,
  setEditLimitUnit,
  editUnlimited,
  setEditUnlimited,
  editingUsage,
  credentials,
  credentialBalanceMap,
  editCredDropdownRef,
  editCredDropdownOpen,
  setEditCredDropdownOpen,
  credSearchQuery,
  setCredSearchQuery,
  unitLabel,
  formatDate,
  getKeyStatus,
  handleUpdate,
  isUpdating,
}: EditKeyDialogProps) {
  const { t } = useTranslation()

  if (!editingKey) {
    return <Dialog open={false} onOpenChange={(open) => !open && setEditingKey(null)} />
  }

  const status = getKeyStatus(editingKey)
  const visual = STATUS_VISUAL[status]
  const serial = `#${String(editingKey.id).padStart(3, '0')}`
  const remaining = getRemainingBreakdown(editingKey.expiresAt)
  const isActiveWithExpiry =
    editingKey.enabled &&
    editingKey.activatedAt != null &&
    editingKey.expiresAt != null &&
    remaining !== null &&
    !remaining.expired

  const preview = computeEditedExpiryPreview(
    editingKey,
    editDuration,
    editDurationUnit,
    editExpiryDirty,
  )

  const isDurationValid =
    editMode !== 'date' ||
    !editExpiryDirty ||
    editDuration === null ||
    (typeof editDuration === 'number' && Number.isFinite(editDuration) && editDuration >= 1)

  const isQuotaValid =
    editMode !== 'quota' || editUnlimited || parsePositiveQuota(editSpendingLimitInput) !== null

  const mixed = editBoundCredentialIds.length > 0 && editBoundCodexIds.length > 0
  const canSubmit =
    Boolean(editName.trim()) && !nameConflict && isDurationValid && isQuotaValid && !isUpdating && !mixed

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault()
    if (!canSubmit) return
    handleUpdate()
  }

  const renderRemainingBadge = () => {
    if (!remaining) return null
    if (remaining.expired) {
      return (
        <span className="shrink-0 rounded-[5px] bg-warn-soft px-1.5 py-0.5 text-[10.5px] font-semibold text-warn">
          {t('apiKeys.expiredStatusNote')}
        </span>
      )
    }
    const text =
      remaining.days > 0
        ? t('apiKeys.remainingDaysHours', { days: remaining.days, hours: remaining.hours })
        : remaining.hours > 0
          ? t('apiKeys.remainingHoursMinutes', {
              hours: remaining.hours,
              minutes: remaining.minutes,
            })
          : t('apiKeys.remainingMinutesOnly', { minutes: remaining.minutes })
    return (
      <span className="shrink-0 rounded-[5px] bg-surface-3 px-1.5 py-0.5 font-mono text-[10.5px] font-medium tabular-nums text-ink-2">
        {text}
      </span>
    )
  }

  const renderExpiryPreviewBanner = () => {
    switch (preview.kind) {
      case 'unchanged_expiry':
        return (
          <OutcomeBanner tone="neutral" icon={Clock}>
            {t('apiKeys.keepCurrentExpiryHint')}
          </OutcomeBanner>
        )
      case 'unchanged_expired':
        return (
          <OutcomeBanner tone="warn" icon={AlertTriangle}>
            {t('apiKeys.keepCurrentExpiredHint')}
          </OutcomeBanner>
        )
      case 'unchanged_never':
        return (
          <OutcomeBanner tone="neutral" icon={InfinityIcon}>
            {t('apiKeys.keepCurrentNeverHint')}
          </OutcomeBanner>
        )
      case 'unchanged_from_quota':
        return (
          <OutcomeBanner tone="warn" icon={AlertTriangle}>
            {t('apiKeys.switchingFromQuotaHint')}
          </OutcomeBanner>
        )
      case 'never':
        return (
          <OutcomeBanner tone="hint" icon={InfinityIcon}>
            {t('apiKeys.neverExpiresPreviewHint')}
          </OutcomeBanner>
        )
      case 'invalid':
        return (
          <OutcomeBanner tone="warn" icon={AlertTriangle}>
            {t('apiKeys.durationInvalidHint')}
          </OutcomeBanner>
        )
      case 'extend_existing':
        return (
          <OutcomeBanner tone="hint" icon={CalendarClock}>
            {t('apiKeys.renewPreviewHint', {
              date: formatDate(new Date(preview.targetDateMs).toISOString()),
            })}
          </OutcomeBanner>
        )
      case 'activate_now':
        return (
          <OutcomeBanner tone="hint" icon={CalendarClock}>
            {t('apiKeys.activateNowPreviewHint', {
              date: formatDate(new Date(preview.targetDateMs).toISOString()),
            })}
          </OutcomeBanner>
        )
    }
  }

  return (
    <Dialog open onOpenChange={(open) => !open && !isUpdating && setEditingKey(null)}>
      <DialogContent
        className="flex max-h-[88vh] flex-col gap-0 overflow-hidden rounded-[14px] p-0 sm:max-w-[540px] sm:p-0"
        onEscapeKeyDown={(e) => {
          if (editCredDropdownOpen) {
            e.preventDefault()
            setEditCredDropdownOpen(false)
          }
        }}
      >
        <DialogHeader className={KEY_FORM_HEADER}>
          <span className={KEY_FORM_ICON}>
            <Pencil className="size-5" aria-hidden="true" />
          </span>
          <div className="flex flex-wrap items-center gap-2">
            <DialogTitle className="text-[17px] font-semibold tracking-tight text-ink">
              {t('apiKeys.editDialogTitle')}
            </DialogTitle>
            <span className="rounded-[5px] bg-surface-3 px-1.5 py-0.5 font-mono text-[11px] font-medium tabular-nums text-ink-2">
              {serial}
            </span>
            <span className={`${TAG_BASE} ${visual.cls}`}>
              <span className={`size-[5px] flex-none rounded-full ${visual.pip}`} aria-hidden="true" />
              {t(visual.labelKey)}
            </span>
          </div>
          <DialogDescription className="font-mono text-[11.5px] sm:truncate">
            {t('apiKeys.editDialogMeta', {
              maskedKey: formatMaskedApiKey(editingKey.key),
              date: formatDate(editingKey.createdAt),
            })}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col">
          <div className={KEY_FORM_BODY}>
            <KeyNameSection
              inputId="edit-key-name"
              value={editName}
              onChange={setEditName}
              nameConflict={nameConflict}
              showRequiredError={editName.trim() === ''}
              disabled={isUpdating}
            />

            <section aria-label={t('apiKeys.sectionAccessLimits')} className="space-y-3.5">
              <LimitModeSwitch value={editMode} onChange={setEditMode} disabled={isUpdating} />

              {editMode === 'date' ? (
                <div className="space-y-2.5">
                  {/* 当前有效期状态概览 */}
                  {editingKey.spendingLimit == null && (
                    <div className="flex items-center justify-between gap-2 rounded-[8px] border-[0.5px] border-hairline bg-surface px-3 py-2 text-[11.5px]">
                      <div className="min-w-0 truncate text-ink-2">
                        {editingKey.expiresAt ? (
                          <span className="font-mono tabular-nums">
                            {t('apiKeys.currentExpiryLabel', {
                              date: formatDate(editingKey.expiresAt),
                            })}
                          </span>
                        ) : (
                          t('apiKeys.neverExpires')
                        )}
                      </div>
                      {renderRemainingBadge()}
                    </div>
                  )}

                  <div>
                    <div className="mb-2 flex items-center justify-between gap-2">
                      <span className="text-[11.5px] font-medium text-ink-2">
                        {t('apiKeys.renewDurationLabel')}
                      </span>
                      {editExpiryDirty ? (
                        <button
                          type="button"
                          disabled={isUpdating}
                          onClick={onResetExpiry}
                          className="inline-flex items-center gap-1 rounded-[5px] px-1.5 py-0.5 text-[11px] font-medium text-brand transition-opacity hover:opacity-80 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand disabled:opacity-50"
                        >
                          <RotateCcw className="size-3" aria-hidden="true" />
                          {t('apiKeys.resetKeepCurrent')}
                        </button>
                      ) : (
                        <span className="rounded-[5px] bg-surface-3 px-1.5 py-0.5 text-[10.5px] font-medium text-ink-3">
                          {t('apiKeys.keepCurrentLabel')}
                        </span>
                      )}
                    </div>

                    <div
                      role="radiogroup"
                      aria-label={t('apiKeys.renewDurationLabel')}
                      className="grid grid-cols-2 gap-2 sm:grid-cols-4"
                    >
                      {QUICK_DURATION_OPTIONS.map((opt) => {
                        const active = editDuration === opt.value && editDurationUnit === opt.unit
                        const label = isActiveWithExpiry
                          ? `+${opt.value} ${unitLabel(opt.unit)}`
                          : `${opt.value} ${unitLabel(opt.unit)}`
                        return (
                          <button
                            key={`${opt.value}-${opt.unit}`}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            disabled={isUpdating}
                            onClick={() => {
                              setEditDuration(opt.value)
                              setEditDurationUnit(opt.unit)
                              setEditExpiryDirty(true)
                            }}
                            className={`${PRESET_TILE_BASE} ${active ? PRESET_TILE_ACTIVE : PRESET_TILE_IDLE}`}
                          >
                            {label}
                          </button>
                        )
                      })}
                      <button
                        type="button"
                        role="radio"
                        aria-checked={editDuration === null}
                        disabled={isUpdating}
                        onClick={() => {
                          setEditDuration(null)
                          setEditExpiryDirty(true)
                        }}
                        className={`${PRESET_TILE_BASE} ${
                          editDuration === null ? PRESET_TILE_ACTIVE : PRESET_TILE_IDLE
                        }`}
                      >
                        {t('apiKeys.neverExpires')}
                      </button>
                    </div>

                    {editDuration !== null && (
                      <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
                        <span className="shrink-0 text-[11.5px] font-medium text-ink-2">
                          {t('apiKeys.customDurationLabel')}
                        </span>
                        <div className="flex items-center gap-1.5">
                          <div className="w-20 shrink-0">
                            <Input
                              type="text"
                              inputMode="numeric"
                              placeholder={t('apiKeys.customDurationPlaceholder')}
                              value={editDuration}
                              onChange={(e) => {
                                setEditDuration(sanitizeDurationInput(e.target.value))
                                setEditExpiryDirty(true)
                              }}
                              onFocus={(e) => e.target.select()}
                              disabled={isUpdating}
                              className="text-center font-mono tabular-nums"
                            />
                          </div>
                          <DurationUnitSwitch
                            value={editDurationUnit}
                            onChange={(unit) => {
                              setEditDurationUnit(unit)
                              setEditExpiryDirty(true)
                            }}
                            disabled={isUpdating}
                          />
                        </div>
                      </div>
                    )}
                  </div>

                  {renderExpiryPreviewBanner()}
                </div>
              ) : (
                <KeyQuotaFields
                  limitUnit={editLimitUnit}
                  onLimitUnitChange={setEditLimitUnit}
                  unlimited={editUnlimited}
                  onUnlimitedChange={setEditUnlimited}
                  limitInput={editSpendingLimitInput}
                  onLimitInputChange={setEditSpendingLimitInput}
                  usage={editingUsage}
                  currentSpendingLimit={editingKey.spendingLimit}
                  currentLimitUnit={editingKey.limitUnit}
                  disabled={isUpdating}
                />
              )}
            </section>

            {mixed && (
              <div role="alert" className="space-y-2 rounded-lg bg-warn-soft p-3 text-[12px] text-warn">
                <p>{t('apiKeys.mixedBinding')}</p>
                <div className="flex flex-wrap gap-2">
                  <Button type="button" variant="outline" size="sm" disabled={isUpdating} onClick={() => setEditBoundCodexIds([])}>
                    {t('apiKeys.keepKiro')}
                  </Button>
                  <Button type="button" variant="outline" size="sm" disabled={isUpdating} onClick={() => setEditBoundCredentialIds([])}>
                    {t('apiKeys.keepCodex')}
                  </Button>
                </div>
              </div>
            )}
            <KeyAccountSection
              credentials={credentials}
              balanceMap={credentialBalanceMap}
              selected={editBoundCredentialIds}
              onChange={setEditBoundCredentialIds}
              dropdownRef={editCredDropdownRef}
              open={editCredDropdownOpen}
              onOpenChange={setEditCredDropdownOpen}
              searchQuery={credSearchQuery}
              onSearchChange={setCredSearchQuery}
              disabled={isUpdating || editBoundCodexIds.length > 0}
            />

            <CodexKeyAccountSection
              selected={editBoundCodexIds}
              onChange={setEditBoundCodexIds}
              disabled={isUpdating || editBoundCredentialIds.length > 0}
            />
          </div>

          <DialogFooter className="shrink-0 border-t-[0.5px] border-hairline bg-panel-foot px-5 py-3 sm:px-6 sm:py-3.5">
            <Button
              type="button"
              variant="outline"
              className="min-w-[72px]"
              onClick={() => setEditingKey(null)}
              disabled={isUpdating}
            >
              {t('common.cancel')}
            </Button>
            <Button type="submit" className="min-w-[88px]" disabled={!canSubmit}>
              {isUpdating && <RefreshCw className="animate-spin" aria-hidden="true" />}
              {isUpdating ? t('apiKeys.savingButton') : t('common.save')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
