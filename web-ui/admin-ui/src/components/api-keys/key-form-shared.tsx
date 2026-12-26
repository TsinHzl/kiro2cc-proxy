// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 创建 / 编辑 API Key 弹窗共享表单模块（遵循 DESIGN.md 令牌、玻璃层次与双语无障碍约定）
import { useTranslation } from 'react-i18next'
import {
  AlertCircle,
  AlertTriangle,
  Check,
  Clock,
  Coins,
  DollarSign,
  Infinity as InfinityIcon,
  ShieldCheck,
  type LucideIcon,
} from 'lucide-react'
import { Field } from '@/components/credential-form-kit'
import { Input } from '@/components/ui/input'
import { Progress } from '@/components/ui/progress'
import { CredentialMultiSelect } from '@/components/api-keys/credential-multi-select'
import {
  QUOTA_PRESETS,
  parsePositiveQuota,
  sanitizeQuotaInput,
  type DurationUnit,
  type LimitMode,
  type QuotaUnit,
} from '@/lib/api-key-form'
import { localeTag } from '@/lib/locale'
import type { BalanceResponse, CredentialStatusItem, UsageSummary } from '@/types/api'

export const KEY_FORM_HEADER =
  'grid shrink-0 grid-cols-[auto_minmax(0,1fr)] items-center gap-x-3 gap-y-1 space-y-0 border-b-[0.5px] border-hairline py-4 pl-5 pr-12 text-left sm:py-[18px] sm:pl-6'

export const KEY_FORM_ICON =
  'row-span-2 grid size-10 place-items-center rounded-[12px] bg-brand-soft text-brand'

export const KEY_FORM_BODY =
  'min-h-0 flex-1 space-y-5 overflow-y-auto px-5 py-[18px] [scrollbar-width:none] sm:px-6 [&::-webkit-scrollbar]:hidden [&_label]:text-[12px] [&_label]:font-semibold [&_label]:text-ink'

export const PRESET_TILE_BASE =
  'flex h-8 items-center justify-center rounded-[7px] px-2 text-[11.5px] tabular-nums whitespace-nowrap transition-all duration-150 active:scale-[0.985] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand disabled:pointer-events-none disabled:opacity-50'

export const PRESET_TILE_ACTIVE =
  'bg-brand font-semibold text-brand-fg shadow-hair focus-visible:ring-offset-2'

export const PRESET_TILE_IDLE =
  'bg-surface bg-control-glass font-medium text-ink-2 shadow-hair hover:bg-surface-3 hover:text-ink'

export function formatUnitWord(
  value: number,
  unit: DurationUnit,
  t: (key: string) => string,
): string {
  if (unit === 'hours') {
    return t(value === 1 ? 'apiKeys.hourUnitSingular' : 'apiKeys.hoursUnit')
  }
  return t(value === 1 ? 'apiKeys.dayUnitSingular' : 'apiKeys.daysUnit')
}

export function OutcomeBanner({
  tone = 'neutral',
  icon: Icon,
  children,
}: {
  tone?: 'neutral' | 'hint' | 'brand' | 'warn' | 'danger'
  icon: LucideIcon
  children: React.ReactNode
}) {
  const frame = 'rounded-[8px] border-[0.5px] px-3 py-2'
  const toneClass = {
    neutral: 'text-ink-2',
    hint: 'text-brand',
    brand: `${frame} border-brand-line bg-brand-soft text-brand`,
    warn: `${frame} border-warn-line bg-warn-soft text-warn`,
    danger: `${frame} border-danger-line bg-danger-soft text-danger`,
  }[tone]

  return (
    <div
      className={`flex items-start gap-2 text-[11.5px] leading-[1.45] ${toneClass}`}
    >
      <Icon className="mt-[2px] size-3.5 shrink-0" aria-hidden="true" />
      <div className="min-w-0 flex-1">{children}</div>
    </div>
  )
}

export function KeyNameSection({
  inputId,
  value,
  onChange,
  nameConflict,
  showRequiredError,
  disabled,
  autoFocus,
}: {
  inputId: string
  value: string
  onChange: (v: string) => void
  nameConflict: boolean
  showRequiredError?: boolean
  disabled?: boolean
  autoFocus?: boolean
}) {
  const { t } = useTranslation()

  return (
    <section aria-label={t('apiKeys.sectionBasicInfo')}>
      <Field label={t('apiKeys.nameLabel')} htmlFor={inputId} required>
        <Input
          id={inputId}
          className="h-9 rounded-[8px] bg-surface bg-control-glass"
          autoFocus={autoFocus}
          maxLength={64}
          placeholder={t('apiKeys.namePlaceholder')}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          disabled={disabled}
          aria-invalid={nameConflict || showRequiredError || undefined}
        />
        {nameConflict && (
          <p className="mt-1.5 flex items-center gap-1 text-[11px] font-medium text-danger" role="alert">
            <AlertCircle className="size-3 shrink-0" aria-hidden="true" />
            <span>{t('apiKeys.nameConflict')}</span>
          </p>
        )}
        {!nameConflict && showRequiredError && (
          <p className="mt-1.5 flex items-center gap-1 text-[11px] font-medium text-danger" role="alert">
            <AlertCircle className="size-3 shrink-0" aria-hidden="true" />
            <span>{t('apiKeys.nameRequired')}</span>
          </p>
        )}
      </Field>
    </section>
  )
}

export function LimitModeSwitch({
  value,
  onChange,
  disabled,
}: {
  value: LimitMode
  onChange: (mode: LimitMode) => void
  disabled?: boolean
}) {
  const { t } = useTranslation()
  const options: { key: LimitMode; icon: LucideIcon; label: string; hint: string }[] = [
    {
      key: 'date',
      icon: Clock,
      label: t('apiKeys.byDateButton'),
      hint: t('apiKeys.byDateHint'),
    },
    {
      key: 'quota',
      icon: DollarSign,
      label: t('apiKeys.byQuotaButton'),
      hint: t('apiKeys.byQuotaHint'),
    },
  ]

  return (
    <Field label={t('apiKeys.limitModeLabel')}>
      <div
        role="radiogroup"
        aria-label={t('apiKeys.limitModeLabel')}
        className="grid grid-cols-2 gap-2"
      >
        {options.map((opt) => {
          const active = value === opt.key
          const Icon = opt.icon
          return (
            <button
              key={opt.key}
              type="button"
              role="radio"
              aria-checked={active}
              disabled={disabled}
              onClick={() => onChange(opt.key)}
              className={`flex min-h-[52px] items-center gap-1.5 rounded-[8px] px-1.5 py-2 text-left transition-colors duration-150 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand focus-visible:ring-offset-2 disabled:pointer-events-none disabled:opacity-50 sm:gap-2.5 sm:px-3 ${
                active
                  ? 'bg-brand-soft text-brand ring-1 ring-inset ring-brand-line'
                  : 'bg-surface bg-control-glass text-ink-2 shadow-hair hover:text-ink'
              }`}
            >
              <span
                className={`grid size-6 shrink-0 place-items-center rounded-[7px] transition-colors ${
                  active ? 'bg-brand-soft text-brand' : 'bg-surface-2 text-ink-3'
                }`}
              >
                <Icon className="size-3.5" aria-hidden="true" />
              </span>
              <span className="min-w-0 flex-1">
                <span className="block truncate text-[12px] font-semibold leading-tight">
                  {opt.label}
                </span>
                <span className="mt-0.5 block truncate text-[10.5px] leading-tight text-ink-2">
                  {opt.hint}
                </span>
              </span>
              {active && <Check className="size-3.5 shrink-0" aria-hidden="true" />}
            </button>
          )
        })}
      </div>
    </Field>
  )
}

export function DurationUnitSwitch({
  value,
  onChange,
  disabled,
}: {
  value: DurationUnit
  onChange: (unit: DurationUnit) => void
  disabled?: boolean
}) {
  const { t } = useTranslation()
  const units: { key: DurationUnit; label: string }[] = [
    { key: 'hours', label: t('apiKeys.hoursUnit') },
    { key: 'days', label: t('apiKeys.daysUnit') },
  ]

  return (
    <div
      role="radiogroup"
      aria-label={t('apiKeys.validityLabel')}
      className="inline-flex h-[31px] shrink-0 items-center gap-0.5 rounded-[7px] bg-surface-3 bg-track-glass p-0.5"
    >
      {units.map((u) => {
        const active = value === u.key
        return (
          <button
            key={u.key}
            type="button"
            role="radio"
            aria-checked={active}
            disabled={disabled}
            onClick={() => onChange(u.key)}
            className={`flex h-[27px] items-center rounded-[5px] px-2.5 text-[11.5px] transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand disabled:pointer-events-none disabled:opacity-50 ${
              active
                ? 'bg-surface bg-control-glass font-semibold text-ink shadow-hair'
                : 'font-medium text-ink-2 hover:text-ink'
            }`}
          >
            {u.label}
          </button>
        )
      })}
    </div>
  )
}

export function KeyQuotaFields({
  limitUnit,
  onLimitUnitChange,
  unlimited,
  onUnlimitedChange,
  limitInput,
  onLimitInputChange,
  usage,
  currentSpendingLimit,
  currentLimitUnit,
  disabled,
}: {
  limitUnit: QuotaUnit
  onLimitUnitChange: (unit: QuotaUnit) => void
  unlimited: boolean
  onUnlimitedChange: (unlimited: boolean) => void
  limitInput: string
  onLimitInputChange: (val: string) => void
  /** 编辑模式可选传入当前 Key 累计用量，用于进度与超额提示 */
  usage?: UsageSummary
  currentSpendingLimit?: number | null
  currentLimitUnit?: QuotaUnit
  disabled?: boolean
}) {
  const { t } = useTranslation()
  const presets = QUOTA_PRESETS[limitUnit]
  const parsedAmount = parsePositiveQuota(limitInput)
  const unitOptions: { key: QuotaUnit; icon: LucideIcon; label: string; hint: string }[] = [
    {
      key: 'usd',
      icon: DollarSign,
      label: t('apiKeys.usdEstimate'),
      hint: t('apiKeys.usdEstimateHint'),
    },
    {
      key: 'credits',
      icon: Coins,
      label: t('apiKeys.realCredits'),
      hint: t('apiKeys.realCreditsHint'),
    },
  ]

  const formatAmount = (amount: number, unit: QuotaUnit) =>
    unit === 'credits' ? `${amount.toLocaleString(localeTag())} credits` : `$${amount.toLocaleString(localeTag())}`

  const formatUsdUsed = (val: number) =>
    val > 0 && val < 0.01 ? `$${val.toFixed(4)}` : `$${val.toFixed(2)}`

  // 编辑模式当前用量统计（按用户正在选的计量单位实时对齐）
  const usedInSelectedUnit = usage
    ? limitUnit === 'credits'
      ? usage.totalCredits
      : usage.totalCost
    : null
  const currentLimitDisplay =
    currentSpendingLimit != null && currentLimitUnit === limitUnit ? currentSpendingLimit : null
  const currentPercent =
    usedInSelectedUnit != null && currentLimitDisplay != null && currentLimitDisplay > 0
      ? (usedInSelectedUnit / currentLimitDisplay) * 100
      : null
  const willImmediatelyExceed =
    !unlimited &&
    parsedAmount !== null &&
    usedInSelectedUnit !== null &&
    usedInSelectedUnit >= parsedAmount

  return (
    <div className="space-y-3">
      {usage && usedInSelectedUnit !== null && (
        <div className="space-y-1.5 rounded-[8px] border-[0.5px] border-hairline bg-surface px-3 py-2">
          <div className="flex items-center justify-between gap-2 text-[11.5px]">
            <span className="font-medium text-ink-2">
              {currentLimitDisplay !== null
                ? t('apiKeys.currentUsageProgress', {
                    used:
                      limitUnit === 'credits'
                        ? `${usedInSelectedUnit.toFixed(2)} cr`
                        : formatUsdUsed(usedInSelectedUnit),
                    limit:
                      limitUnit === 'credits'
                        ? `${currentLimitDisplay.toFixed(2)} cr`
                        : `$${currentLimitDisplay.toFixed(2)}`,
                  })
                : t('apiKeys.currentUsageOnly', {
                    used:
                      limitUnit === 'credits'
                        ? `${usedInSelectedUnit.toFixed(2)} cr`
                        : formatUsdUsed(usedInSelectedUnit),
                  })}
            </span>
            {currentPercent !== null && (
              <span className="font-mono text-[11px] font-semibold tabular-nums text-ink-2">
                {Math.round(currentPercent)}%
              </span>
            )}
          </div>
          {currentPercent !== null && (
            <Progress value={Math.min(100, Math.max(0, currentPercent))} className="h-1.5 rounded-full" />
          )}
        </div>
      )}

      <Field label={t('apiKeys.meteringUnitLabel')}>
        <div
          role="radiogroup"
          aria-label={t('apiKeys.meteringUnitLabel')}
          className="grid grid-cols-2 gap-1 rounded-[9px] bg-surface-3 bg-track-glass p-[3px]"
        >
          {unitOptions.map((opt) => {
            const active = limitUnit === opt.key
            const Icon = opt.icon
            return (
              <button
                key={opt.key}
                type="button"
                role="radio"
                aria-checked={active}
                disabled={disabled}
                onClick={() => onLimitUnitChange(opt.key)}
                className={`flex items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left transition-all duration-150 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand disabled:pointer-events-none disabled:opacity-50 ${
                  active
                    ? 'bg-surface bg-control-glass text-ink shadow-hair'
                    : 'text-ink-2 hover:text-ink'
                }`}
              >
                <span
                  className={`grid size-6 shrink-0 place-items-center rounded-[6px] transition-colors ${
                    active ? 'bg-brand-soft text-brand' : 'bg-surface-2 text-ink-3'
                  }`}
                >
                  <Icon className="size-3.5" aria-hidden="true" />
                </span>
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-[12px] font-semibold leading-tight">
                    {opt.label}
                  </span>
                  <span className="block truncate text-[10px] leading-tight text-ink-3">
                    {opt.hint}
                  </span>
                </span>
              </button>
            )
          })}
        </div>
      </Field>

      <Field
        label={t('apiKeys.quotaLimitLabel', {
          unit: limitUnit === 'credits' ? 'credits' : t('apiKeys.unitUsd'),
        })}
      >
        <div
          role="radiogroup"
          aria-label={t('apiKeys.quotaLimitLabel', {
            unit: limitUnit === 'credits' ? 'credits' : t('apiKeys.unitUsd'),
          })}
          className="grid grid-cols-2 gap-2 sm:grid-cols-4"
        >
          <button
            type="button"
            role="radio"
            aria-checked={unlimited}
            disabled={disabled}
            onClick={() => onUnlimitedChange(true)}
            className={`${PRESET_TILE_BASE} ${unlimited ? PRESET_TILE_ACTIVE : PRESET_TILE_IDLE}`}
          >
            {t('apiKeys.unlimitedQuotaButton')}
          </button>
          {presets.map((amount) => {
            const active = !unlimited && parsedAmount === amount
            return (
              <button
                key={amount}
                type="button"
                role="radio"
                aria-checked={active}
                disabled={disabled}
                onClick={() => {
                  onUnlimitedChange(false)
                  onLimitInputChange(String(amount))
                }}
                className={`${PRESET_TILE_BASE} ${active ? PRESET_TILE_ACTIVE : PRESET_TILE_IDLE}`}
              >
                {limitUnit === 'credits'
                  ? amount.toLocaleString(localeTag())
                  : `$${amount.toLocaleString(localeTag())}`}
              </button>
            )
          })}
        </div>

        {!unlimited && (
          <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
            <span className="shrink-0 text-[11.5px] font-medium text-ink-2">
              {t('apiKeys.customQuotaLabel')}
            </span>
            <div className="w-40 shrink-0">
              <Input
                type="text"
                inputMode="decimal"
                prefix={limitUnit === 'usd' ? '$' : undefined}
                unit={limitUnit === 'credits' ? 'credits' : undefined}
                placeholder={t('apiKeys.customQuotaPlaceholder')}
                value={limitInput}
                onChange={(e) => onLimitInputChange(sanitizeQuotaInput(e.target.value))}
                onFocus={(e) => e.target.select()}
                disabled={disabled}
                className="font-mono tabular-nums"
              />
            </div>
          </div>
        )}
      </Field>

      {unlimited ? (
        <OutcomeBanner tone="hint" icon={InfinityIcon}>
          {t('apiKeys.unlimitedQuotaHint')}
        </OutcomeBanner>
      ) : parsedAmount === null ? (
        <OutcomeBanner tone="warn" icon={AlertTriangle}>
          {t('apiKeys.quotaInvalidHint')}
        </OutcomeBanner>
      ) : willImmediatelyExceed ? (
        <OutcomeBanner tone="warn" icon={AlertTriangle}>
          {t('apiKeys.quotaAlreadyExceededWarn', {
            used:
              limitUnit === 'credits'
                ? `${usedInSelectedUnit.toFixed(2)} credits`
                : formatUsdUsed(usedInSelectedUnit),
          })}
        </OutcomeBanner>
      ) : (
        <OutcomeBanner tone="hint" icon={ShieldCheck}>
          {t('apiKeys.quotaAutoStopHint', { amount: formatAmount(parsedAmount, limitUnit) })}
        </OutcomeBanner>
      )}
    </div>
  )
}

export function KeyAccountSection({
  credentials,
  balanceMap,
  selected,
  onChange,
  dropdownRef,
  open,
  onOpenChange,
  searchQuery,
  onSearchChange,
  disabled,
}: {
  credentials: CredentialStatusItem[] | undefined
  balanceMap: Map<number, BalanceResponse>
  selected: number[]
  onChange: (ids: number[]) => void
  dropdownRef: React.RefObject<HTMLDivElement>
  open: boolean
  onOpenChange: (open: boolean) => void
  searchQuery: string
  onSearchChange: (q: string) => void
  disabled?: boolean
}) {
  const { t } = useTranslation()
  if (!credentials?.length && selected.length === 0) return null

  return (
    <section aria-label={t('apiKeys.sectionAccountBinding')}>
      <Field label={t('apiKeys.boundAccountsLabel')} hint={t('apiKeys.bindAccountsHint')}>
        <CredentialMultiSelect
          credentials={credentials ?? []}
          balanceMap={balanceMap}
          selected={selected}
          onChange={onChange}
          dropdownRef={dropdownRef}
          open={open}
          onOpenChange={onOpenChange}
          searchQuery={searchQuery}
          onSearchChange={onSearchChange}
          disabled={disabled}
        />
      </Field>
    </section>
  )
}
