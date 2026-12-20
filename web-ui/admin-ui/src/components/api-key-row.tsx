// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useTranslation } from 'react-i18next'
import {
  Check,
  Copy,
  FileText,
  Globe,
  KeyRound,
  KeySquare,
  Link2,
  MoreHorizontal,
  Pencil,
  Power,
  RotateCcw,
  Trash2,
} from 'lucide-react'
import { ChatGptIcon, ClaudeIcon } from '@/components/brand-icons'
import { CELL, DataCheckbox, ICON_BTN, ROW_HOVER } from '@/components/table-kit'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { quotaTone as quotaGradTone } from '@/components/ui/progress'
import { formatCompactToken, formatCredits, localeTag } from '@/lib/locale'
import type { ApiKeyItem, UsageSummary } from '@/types/api'

export type KeyStatus = 'active' | 'disabled' | 'expired'

/** 配额占用按 60/85 阈值切色（越高越坏，与账号页「剩余越高越好」方向相反） */
export function quotaTone(percent: number) {
  if (percent >= 85) return { stroke: 'stroke-danger', text: 'text-danger', bar: 'bg-danger' }
  if (percent >= 60) return { stroke: 'stroke-warn', text: 'text-warn', bar: 'bg-warn' }
  return { stroke: 'stroke-ok', text: 'text-ok', bar: 'bg-ok' }
}

/** 状态徽章配色（设计稿 .tag ok/off/warn + .pip）；详情页页头复用同一份，避免两处配色漂移 */
export const STATUS_VISUAL: Readonly<Record<KeyStatus, { cls: string; pip: string; labelKey: string }>> = {
  active: { cls: 'bg-ok-soft text-ok', pip: 'bg-ok', labelKey: 'apiKeys.statusActive' },
  expired: { cls: 'bg-warn-soft text-warn', pip: 'bg-warn', labelKey: 'apiKeys.statusExpired' },
  disabled: { cls: 'bg-surface-3 text-ink-3', pip: 'bg-ink-3', labelKey: 'apiKeys.statusDisabled' },
}

export const TAG_BASE =
  'inline-flex h-5 items-center gap-[5px] whitespace-nowrap rounded-[6px] border border-transparent px-[7px] text-[11px] font-semibold'

const pad2 = (n: number) => String(n).padStart(2, '0')

export interface ApiKeyRowProps {
  apiKey: ApiKeyItem
  status: KeyStatus
  /** 有效期口径的补充说明，挂在状态徽章 title 上（表格无独立到期列） */
  statusTitle?: string
  /** >0 且 ≤7 天时给出剩余天数，触发到期警示徽章 */
  expiringInDays: number | null
  usage?: UsageSummary
  usageReady: boolean
  rpm: number
  bound: { label: string; balance: string | null }[]
  selected: boolean
  onToggleSelect: () => void
  copied: boolean
  createdTitle: string
  onCopy: () => void
  /** 生成 ccswitch:// 深链接并跳转，把本行 Key 导入 cc-switch 的 Claude Code 供应商 */
  onImportClaude: () => void
  /** 同上，导入 Codex 供应商 */
  onImportCodex: () => void
  /** 打开「使用密钥」弹窗，按客户端生成接入配置 */
  onUseKey: () => void
  onViewDetail: () => void
  onEdit: () => void
  onDelete: () => void
  onToggleEnabled: () => void
  /** 启停请求进行中：禁用按钮防重复点击 */
  togglePending: boolean
  onResetUsage: () => void
}

export function ApiKeyRow({
  apiKey,
  status,
  statusTitle,
  expiringInDays,
  usage,
  usageReady,
  rpm,
  bound,
  selected,
  onToggleSelect,
  copied,
  createdTitle,
  onCopy,
  onImportClaude,
  onImportCodex,
  onUseKey,
  onViewDetail,
  onEdit,
  onDelete,
  onToggleEnabled,
  togglePending,
  onResetUsage,
}: ApiKeyRowProps) {
  const { t } = useTranslation()
  const visual = STATUS_VISUAL[status]
  const dimmed = status === 'disabled' || status === 'expired'
  const requests = usage?.totalRequests ?? 0
  const formatUsage = (credits?: number) => {
    // 查询成功但没有该 Key 表示无记录；旧接口缺字段不等于零。
    if (!usageReady || (usage && credits == null)) return '—'
    return `${formatCredits(credits ?? 0)} cr`
  }
  const used = apiKey.limitUnit === 'credits' ? usage?.totalCredits ?? 0 : usage?.totalCost ?? 0
  const percent = apiKey.spendingLimit && apiKey.spendingLimit > 0 ? (used / apiKey.spendingLimit) * 100 : 0
  const remainingPct = Math.min(100, Math.max(0, 100 - percent))
  const tone = quotaTone(percent)
  const activated = new Date(apiKey.activatedAt ?? apiKey.createdAt)
  // 后端返回畸形日期时 getFullYear 等会给出 NaN，静默渲染成 NaN-NaN-NaN
  const activatedValid = !Number.isNaN(activated.getTime())
  const boundTitle = bound.map((b) => (b.balance ? `${b.label} ${b.balance}` : b.label)).join('\n')

  return (
    <tr className={`${ROW_HOVER} ${dimmed ? '[&>td:not(:last-child)]:opacity-[.55]' : ''}`}>
      <td className={CELL}>
        <DataCheckbox
          checked={selected}
          onToggle={onToggleSelect}
          label={t('apiKeys.selectRow', { name: apiKey.name })}
        />
      </td>

      {/* 名称（设计稿 .acct）：28px 图钥头像 + 名称 + 副行序号；.pri 优先级徽章无对应字段，不渲染 */}
      <td className={CELL}>
        <div className="flex min-w-0 items-center gap-2.5">
          <span className="grid size-7 flex-none place-items-center rounded-[8px] border border-transparent bg-brand-soft text-brand ring-[0.5px] ring-inset ring-hairline">
            <KeyRound className="size-[13px]" strokeWidth={1.7} />
          </span>
          <div className="min-w-0">
            <div className="truncate text-[12.5px] font-medium text-ink">{apiKey.name}</div>
            <div className="truncate font-mono text-[10.5px] text-ink-3" title={createdTitle}>
              #{String(apiKey.id).padStart(3, '0')}
            </div>
          </div>
        </div>
      </td>

      {/* KEY（设计稿 .mid）：固定掩码展示 */}
      <td className={CELL}>
        <div className="flex items-center gap-1.5">
          <code className="min-w-0 flex-1 truncate font-mono text-[11.5px] text-ink-2">
            {`${apiKey.key.slice(0, 7)}...${apiKey.key.slice(-4)}`}
          </code>
          <button
            type="button"
            className={ICON_BTN}
            title={t('apiKeys.copyKeyTitle')}
            aria-label={t('apiKeys.copyKeyTitle')}
            onClick={onCopy}
          >
            {copied ? (
              <Check className="size-[15px] text-ok" strokeWidth={1.7} />
            ) : (
              <Copy className="size-[15px]" strokeWidth={1.7} />
            )}
          </button>
        </div>
      </td>

      {/* 状态：到期 ≤7 天时在启用徽章右侧追加警示徽章 */}
      <td className={CELL}>
        <div className="flex flex-wrap items-center gap-1">
          <span className={`${TAG_BASE} ${visual.cls}`} title={statusTitle}>
            <span className={`size-[5px] flex-none rounded-full ${visual.pip}`} aria-hidden="true" />
            {t(visual.labelKey)}
          </span>
          {expiringInDays !== null && (
            <span
              className={`${TAG_BASE} ${status === 'active' ? 'border-transparent bg-surface-3 text-ink-2' : 'border-transparent bg-warn-soft text-warn'}`}
            >
              {t('apiKeys.expiringSoonTag', { count: expiringInDays })}
            </span>
          )}
        </div>
      </td>

      {/* 绑定账号（原「权限范围」降级）：未绑定即全局策略，余额明细挂 title */}
      <td className={CELL}>
        {bound.length === 0 ? (
          <span className="inline-flex items-center gap-[5px] whitespace-nowrap rounded-[6px] border border-transparent bg-brand-soft px-[7px] py-px text-[11px] font-medium text-brand">
            <Globe className="size-[12px] flex-none" strokeWidth={1.7} />
            {t('apiKeys.boundAll')}
          </span>
        ) : (
          <span
            className="inline-flex min-w-0 max-w-full items-center gap-[5px] rounded-[6px] border border-transparent bg-brand-soft px-[7px] py-px text-[11px] font-medium text-brand"
            title={boundTitle}
          >
            <Link2 className="size-[12px] flex-none" strokeWidth={1.7} />
            <span className="truncate">{bound[0].label}</span>
            {bound.length > 1 && <span className="flex-none opacity-70">+{bound.length - 1}</span>}
          </span>
        )}
      </td>

      {/* 消费上限（原「日配额」降级）：无上限时副行给出累计消费，保证费用信息不丢 */}
      <td className={CELL}>
        {apiKey.spendingLimit == null ? (
          <div className="flex flex-col gap-[3px]">
            <span className="text-[11.5px] text-ink-3">{t('apiKeys.limitNone')}</span>
            <span className="font-mono text-[10.5px] tabular-nums text-ink-3">
              {apiKey.limitUnit === 'credits'
                ? `${(usage?.totalCredits ?? 0).toFixed(2)} cr`
                : `$${(usage?.totalCost ?? 0).toFixed(4)}`}
            </span>
          </div>
        ) : (
          <div className="flex min-w-[132px] flex-col gap-[5px]">
            <div className="flex items-baseline justify-between gap-2 font-mono text-[11.5px] tabular-nums text-ink-2">
              <span className="whitespace-nowrap">
                {apiKey.limitUnit === 'credits'
                  ? <>
                    <b className="font-semibold text-ink">{used.toFixed(2)}</b> / {apiKey.spendingLimit.toFixed(2)}
                    <span className="text-ink-3"> cr</span>
                  </>
                  : <>
                    <span className="text-ink-3">$</span>
                    <b className="font-semibold text-ink">{used.toFixed(2)}</b> / {apiKey.spendingLimit.toFixed(2)}
                  </>}
              </span>
              <span className={`font-semibold ${tone.text}`}>{Math.round(percent)}%</span>
            </div>
            <span className="flex h-[5px] overflow-hidden rounded-full bg-track">
              <span
                className="block h-full rounded-full transition-all duration-300"
                style={{ width: `${Math.min(100, Math.max(0, percent))}%`, backgroundImage: quotaGradTone(remainingPct).grad }}
              />
            </span>
          </div>
        )}
      </td>

      {/* 请求次数；输入、输出 Token 分行显示，悬停查看完整数值 */}
      <td className={`${CELL} text-left`}>
        <div className="font-mono text-[12px] font-semibold tabular-nums text-ink">
          {requests.toLocaleString(localeTag())}
          <span className="ml-0.5 text-[10px] font-normal text-ink-3">{t('apiKeys.requestsUnit')}</span>
        </div>
        <div
          className="mt-0.5 whitespace-nowrap font-mono text-[10.5px] font-medium tabular-nums"
          title={t('apiKeys.tokenIoTitle', {
            input: (usage?.totalInputTokens ?? 0).toLocaleString(localeTag()),
            output: (usage?.totalOutputTokens ?? 0).toLocaleString(localeTag()),
          })}
        >
          <div className="text-blue-700 dark:text-blue-300">
            {t('apiKeys.tokenInput', { value: formatCompactToken(usage?.totalInputTokens ?? 0) })}
          </div>
          <div className="text-ok">
            {t('apiKeys.tokenOutput', { value: formatCompactToken(usage?.totalOutputTokens ?? 0) })}
          </div>
        </div>
      </td>

      {/* 实时 RPM（原「RPM 上限」降级）：0 时设计稿显示破折号 */}
      <td className={`${CELL} text-right`}>
        {rpm > 0 ? (
          <span className="font-mono text-[12px] font-semibold tabular-nums text-brand">{rpm}</span>
        ) : (
          <span className="text-ink-3">—</span>
        )}
      </td>

      <td className={CELL}>
        <div className="space-y-0.5 whitespace-nowrap text-left text-[11.5px] text-ink-3">
          <div>
            {t('apiKeys.usageToday')}
            <span className="font-mono font-semibold tabular-nums text-ink">{formatUsage(usage?.todayCredits)}</span>
          </div>
          <div>
            {t('apiKeys.usageLast30Days')}
            <span className="font-mono font-semibold tabular-nums text-ink">{formatUsage(usage?.last30DaysCredits)}</span>
          </div>
        </div>
      </td>

      {/* 启用时间（原「最后使用」降级：后端无 lastUsedAt） */}
      <td className={CELL}>
        <span className="whitespace-nowrap text-[11.5px] text-ink-2">
          {activatedValid ? (
            <>
              {`${activated.getFullYear()}-${pad2(activated.getMonth() + 1)}-${pad2(activated.getDate())}`}
              <small className="block text-[10px] tracking-[0.01em] text-ink-3">
                {`${pad2(activated.getHours())}:${pad2(activated.getMinutes())}`}
              </small>
            </>
          ) : (
            <span className="text-ink-3">—</span>
          )}
        </span>
      </td>

      {/* 操作（设计稿 .rowops）：开关 → 分隔 → 图标钮 → ⋯ 菜单；破坏性操作只在菜单内 */}
      <td className={`${CELL} text-right`}>
        <div className="flex items-center justify-end gap-[2px]">
          {/* 启停按钮（替代原 Switch 滑块）：动作语义——启用中显示「禁用」（danger 红），禁用后显示「启用」（荧光绿，与账号管理页一致） */}
          <button
            type="button"
            onClick={onToggleEnabled}
            disabled={togglePending}
            aria-label={t('apiKeys.toggleEnabledLabel', { name: apiKey.name })}
            className={
              !apiKey.enabled
                ? 'inline-flex h-[26px] flex-none items-center gap-[5px] rounded-[6px] px-[8px] text-[11.5px] font-medium text-enable transition-colors hover:bg-surface-3 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand disabled:cursor-not-allowed disabled:opacity-50'
                : 'inline-flex h-[26px] flex-none items-center gap-[5px] rounded-[6px] px-[8px] text-[11.5px] font-medium text-danger transition-colors hover:bg-surface-3 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand disabled:cursor-not-allowed disabled:opacity-50'
            }
          >
            <Power className="size-[13px]" strokeWidth={1.7} />
            {apiKey.enabled ? t('apiKeys.disableAction') : t('apiKeys.enableAction')}
          </button>
          <span aria-hidden="true" className="mx-[5px] h-4 w-[0.5px] flex-none bg-hairline" />
          <button
            type="button"
            className={ICON_BTN}
            title={t('apiKeys.useKeyAction')}
            aria-label={t('apiKeys.useKeyAction')}
            onClick={onUseKey}
          >
            <KeySquare className="size-[15px]" strokeWidth={1.7} />
          </button>
          {/* cc-switch 一键导入：Claude Code 与 Codex 是两个独立供应商，各占一条深链接 */}
          <button
            type="button"
            className={ICON_BTN}
            title={t('apiKeys.importCcSwitchClaude')}
            aria-label={t('apiKeys.importCcSwitchClaude')}
            onClick={onImportClaude}
          >
            <ClaudeIcon className="size-[15px]" />
          </button>
          <button
            type="button"
            className={ICON_BTN}
            title={t('apiKeys.importCcSwitchCodex')}
            aria-label={t('apiKeys.importCcSwitchCodex')}
            onClick={onImportCodex}
          >
            <ChatGptIcon className="size-[15px]" />
          </button>
          <span aria-hidden="true" className="mx-[5px] h-4 w-[0.5px] flex-none bg-hairline" />
          <button
            type="button"
            className={ICON_BTN}
            title={t('apiKeys.viewLogsTitle')}
            aria-label={t('apiKeys.viewLogsTitle')}
            onClick={onViewDetail}
          >
            <FileText className="size-[15px]" strokeWidth={1.7} />
          </button>
          <button
            type="button"
            className={ICON_BTN}
            title={t('apiKeys.editTitle')}
            aria-label={t('apiKeys.editTitle')}
            onClick={onEdit}
          >
            <Pencil className="size-[15px]" strokeWidth={1.7} />
          </button>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <button
                type="button"
                className={ICON_BTN}
                title={t('credentials.moreActions')}
                aria-label={t('credentials.moreActions')}
              >
                <MoreHorizontal className="size-[15px]" strokeWidth={1.7} />
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent>
              {/* 与旧卡片同条件：无请求记录时不可重置 */}
              <DropdownMenuItem onSelect={onResetUsage} disabled={requests === 0}>
                <RotateCcw className="size-[13px]" strokeWidth={1.7} />
                {t('apiKeys.resetUsageTitle')}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem danger onSelect={onDelete}>
                <Trash2 className="size-[13px]" strokeWidth={1.7} />
                {t('common.delete')}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </td>
    </tr>
  )
}
