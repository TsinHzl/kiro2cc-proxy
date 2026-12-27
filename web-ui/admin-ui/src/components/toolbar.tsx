// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useRef, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Search, X } from 'lucide-react'
import { useNowTick } from '@/hooks/use-now-tick'
import { cn } from '@/lib/utils'
import { formatAgo } from '@/lib/locale'

/**
 * 设计稿 `.toolbar` 系视觉原语（design.md 决策 8）。
 *
 * 只承载展示与通用交互（⌘K 聚焦、相对时间刷新），分段口径与筛选语义留在调用方。
 */

/** mac 显示 ⌘K，其余平台显示 Ctrl K；navigator.platform 已废弃，优先取 UA-CH 的 userAgentData */
const PLATFORM =
  (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData?.platform ?? navigator.platform
// 大小写不敏感：UA-CH 返回 'macOS'，旧 API 返回 'MacIntel'
const SHORTCUT_HINT = /mac|iphone|ipad/i.test(PLATFORM) ? '⌘K' : 'Ctrl K'

/** 工具栏容器（设计稿 .toolbar） */
export function Toolbar({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn('flex shrink-0 flex-wrap items-center gap-2 pb-[11px] pt-[14px]', className)}>{children}</div>
}

export interface SearchBoxProps {
  value: string
  onChange: (value: string) => void
  placeholder: string
  /** 清除按钮的 aria-label */
  clearLabel: string
  /** false 时不注册 ⌘K / Ctrl+K 全局聚焦，也不渲染快捷键提示（同页多个搜索框时用） */
  shortcut?: boolean
  /** 容器宽度类名，默认 w-[236px]（设计稿 .search）；须为源码中的静态字符串，否则被 Tailwind purge */
  widthClass?: string
}

/** 搜索框（设计稿 .search）：⌘K 聚焦 + 有值时切换为清除按钮 */
export function SearchBox({
  value,
  onChange,
  placeholder,
  clearLabel,
  shortcut = true,
  widthClass = 'w-[236px]',
}: SearchBoxProps) {
  const inputRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    if (!shortcut) return
    function onKeyDown(e: KeyboardEvent) {
      // CapsLock 开启或同时按下 Shift 时 e.key 为大写 'K'
      if (e.key.toLowerCase() !== 'k' || !(e.metaKey || e.ctrlKey)) return
      const el = document.activeElement
      // 焦点已在输入类元素时不劫持
      if (el instanceof HTMLElement && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable)) return
      e.preventDefault()
      inputRef.current?.focus()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [shortcut])

  return (
    <label
      className={`flex h-[32px] ${widthClass} max-md:w-full max-md:min-w-[160px] max-md:flex-1 shrink-0 items-center gap-[7px] rounded-[8px] border border-transparent bg-surface bg-control-glass px-2.5 text-ink-3 shadow-hair transition-shadow focus-within:border-brand focus-within:ring-2 focus-within:ring-brand-soft`}
    >
      <Search className="size-[14px] shrink-0" />
      <input
        ref={inputRef}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        aria-label={placeholder}
        className="w-full border-0 bg-transparent text-[12.5px] text-ink outline-none placeholder:text-ink-3"
      />
      {value ? (
        <button
          type="button"
          onClick={() => onChange('')}
          aria-label={clearLabel}
          className="grid size-4 shrink-0 place-items-center rounded-full bg-surface-3 text-ink-3 transition-colors hover:text-ink"
        >
          <X className="size-[11px]" />
        </button>
      ) : (
        shortcut && (
          <kbd
            aria-hidden="true"
            className="shrink-0 rounded-[5px] border-[0.5px] border-hairline-2 bg-surface-2 px-1.5 py-[1px] font-mono text-[10px] font-medium text-ink-3 shadow-[0_1px_0_var(--hairline)]"
          >
            {SHORTCUT_HINT}
          </kbd>
        )
      )}
    </label>
  )
}

export interface SegmentedOption<T extends string> {
  key: T
  label: string
  icon?: ReactNode
  /** 圆点色类名（如 bg-ok）；须为源码中的静态字符串，否则被 Tailwind purge */
  pipClass?: string
  /** 计数徽标；undefined 时不渲染 */
  count?: number
}

export interface SegmentedProps<T extends string> {
  value: T
  onChange: (value: T) => void
  /** radiogroup 的 aria-label */
  groupLabel: string
  options: SegmentedOption<T>[]
  /** 尺寸：default 用于工具栏/弹窗；sm 用于页头面包屑行等紧凑场景 */
  size?: 'default' | 'sm'
  /** 外观：default 为灰色轨道；transparent 轨道透明，选中项为品牌浅色胶囊 */
  appearance?: 'default' | 'transparent'
}

/**
 * 分段筛选（设计稿 .seg）：互斥单选用 radiogroup 语义。
 * 未做 roving tabindex，各按钮均可 Tab 到达，键盘可达性不受影响。
 */
export function Segmented<T extends string>({
  value,
  onChange,
  groupLabel,
  options,
  size = 'default',
  appearance = 'default',
}: SegmentedProps<T>) {
  const compact = size === 'sm'
  const transparent = appearance === 'transparent'
  return (
    <div
      role="radiogroup"
      aria-label={groupLabel}
      className={cn(
        'flex shrink-0 max-md:max-w-full max-md:overflow-x-auto p-0.5',
        transparent
          ? 'gap-1 bg-transparent shadow-[inset_0_0_0_1px_var(--hairline-2)]'
          : 'gap-0.5 bg-surface-3 bg-track-glass',
        compact ? 'rounded-[6px]' : 'rounded-[8px]'
      )}
    >
      {options.map((opt) => {
        const on = value === opt.key
        return (
          <button
            key={opt.key}
            type="button"
            role="radio"
            aria-checked={on}
            onClick={() => onChange(opt.key)}
            className={cn(
              'flex items-center whitespace-nowrap transition-colors focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand',
              compact
                ? 'h-[17px] gap-1 rounded-[5px] px-2 text-[11px]'
                : transparent
                  ? 'h-[30px] gap-[5px] rounded-[7px] px-3 text-[12px]'
                  : 'h-[27px] gap-[5px] rounded-[6px] px-2.5 text-[12px]',
              transparent
                ? on
                  ? 'bg-brand-soft font-semibold text-brand shadow-[inset_0_0_0_1px_var(--brand-line)]'
                  : 'bg-[color-mix(in_srgb,var(--surface)_55%,transparent)] font-medium text-ink-2 shadow-[inset_0_0_0_1px_var(--hairline-2)] hover:bg-[color-mix(in_srgb,var(--surface)_92%,transparent)] hover:text-ink hover:shadow-[inset_0_0_0_1px_var(--brand-line)]'
                : on
                  ? 'bg-surface bg-control-glass font-semibold text-ink shadow-hair'
                  : 'font-medium text-ink-2 hover:text-ink'
            )}
          >
            {opt.pipClass && <span aria-hidden="true" className={`size-[5px] shrink-0 rounded-full ${opt.pipClass}`} />}
            {opt.icon && (
              <span aria-hidden="true" className={`flex shrink-0 ${on ? '' : 'grayscale opacity-60'}`}>
                {opt.icon}
              </span>
            )}
            {opt.label}
            {opt.count !== undefined && (
              <span
                className={`font-mono tabular-nums ${compact ? 'text-[10px]' : 'text-[10.5px]'} ${
                  on ? 'text-ink-2' : 'text-ink-3'
                }`}
              >
                {opt.count}
              </span>
            )}
          </button>
        )
      })}
    </div>
  )
}

export interface ToggleProps {
  checked: boolean
  onChange: (checked: boolean) => void
  /** 同时作为按钮可访问名，故不另设 aria-label */
  label: string
}

/**
 * 开关（设计稿 logbar 右侧 34×19 switch）：整体为一个 role="switch" 按钮，标签文字含在按钮内 ——
 * 若用 <label> 包 <button>，点击标签会被浏览器转发给按钮而触发两次。
 * 不复用 Radix Switch 组件：其 h-6 w-11 与设计稿尺寸不符且配色未适配设计令牌，
 * 且全站无调用点（原 ui/switch.tsx 已随之移除）。
 */
export function Toggle({ checked, onChange, label }: ToggleProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      onClick={() => onChange(!checked)}
      className="flex shrink-0 items-center gap-[7px] text-[11.5px] text-ink-2 transition-colors hover:text-ink focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
    >
      {label}
      <span
        aria-hidden="true"
        className={`relative h-[19px] w-[34px] shrink-0 rounded-full transition-colors ${
          checked ? 'bg-brand switch-brand-track' : 'bg-hairline-2'
        }`}
      >
        <span
          className={`absolute top-[2.5px] size-[14px] rounded-full bg-surface shadow-hair transition-[left] ${
            checked ? 'left-[17px]' : 'left-[2.5px]'
          }`}
        />
      </span>
    </button>
  )
}

/** 「更新于 X 前」（设计稿 .refresh-note）；dataUpdatedAt 为 0（尚未取到数据）时不渲染 */
export function UpdatedAgo({ dataUpdatedAt }: { dataUpdatedAt: number }) {
  const { t } = useTranslation()
  // 纯时间推移的展示，复用全局 30s 共享心跳重渲染，避免文案冻结在首次渲染时刻
  const nowMs = useNowTick()

  // 无数据时也占位渲染：工具栏是 flex-wrap，手机端该 span 会独占一行，
  // 条件渲染会让数据到达后凭空多出一行（430/600/640/940/980px 实测 +24.5px），整页下移。
  // 占位文本必须与首次渲染的「更新于 0 秒前」逐字同宽：固定宽度会在部分视口让工具栏常驻多出一行
  const ready = dataUpdatedAt > 0
  const placeholder = t('credentials.updatedAgo', { time: t('credentials.secondsAgo', { count: 0 }) })
  return (
    <span
      className={`ml-auto shrink-0 text-[11px] text-ink-3 ${ready ? '' : 'invisible'}`}
      aria-hidden={ready ? undefined : true}
    >
      {ready ? t('credentials.updatedAgo', { time: formatAgo(dataUpdatedAt, t, nowMs) }) : placeholder}
    </span>
  )
}
