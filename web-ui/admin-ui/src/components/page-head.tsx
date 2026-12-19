// Copyright (c) 2026 Harllan He. Licensed under MIT.
import type { ReactNode } from 'react'
import { ArrowLeft } from 'lucide-react'
import { useTranslation } from 'react-i18next'

interface PageHeadProps {
  /** 面包屑层级，末级与 title 同文案 */
  crumb: string[]
  title: string
  /** 面包屑行右侧附加控件（如页面内切换 Tab），与面包屑同行展示 */
  crumbExtra?: ReactNode
  /** 与标题同基线的副标题 */
  note?: ReactNode
  /** 右侧动作区 */
  actions?: ReactNode
  /** 传入时在标题左侧渲染返回按钮 */
  onBack?: () => void
}

/** 页头（设计稿 .head）：面包屑 + 19px 标题 + 同基线副标题 + 右侧动作区 */
export function PageHead({ crumb, title, crumbExtra, note, actions, onBack }: PageHeadProps) {
  const { t } = useTranslation()

  return (
    <div className="mb-5 flex flex-wrap items-end gap-4">
      {/* md+ 允许左侧占据弹性余量并先让副标题折行，避免整体提前把右侧操作条挤到第二行；
          保留默认 min-width: auto（不加 min-w-0），防止标题本身被挤压 */}
      <div className="md:flex-1">
        {/* 仅当面包屑末级与 h1 同文案时才对读屏隐藏（避免连读两次）；
            末级文案与标题不一致的页面必须保留导航层级可读 */}
        {(crumb.length > 0 || crumbExtra) && (
          <div className="mb-1.5 flex items-center gap-1.5 text-[11px] font-medium tracking-[.02em] text-ink-3">
            {crumb.length > 0 && (
              <div
                aria-hidden={crumb[crumb.length - 1] === title || undefined}
                className="flex items-center gap-1.5"
              >
                {crumb.map((seg, i) => (
                  <span key={i} className="inline-flex items-center gap-1.5">
                    {i > 0 && <span className="text-hairline-2">/</span>}
                    {i === crumb.length - 1 ? <b className="font-semibold text-ink-2">{seg}</b> : seg}
                  </span>
                ))}
              </div>
            )}
            {crumbExtra && <div className="ml-2 flex shrink-0 items-center">{crumbExtra}</div>}
          </div>
        )}
        <div className="flex items-center gap-2">
          {onBack && (
            <button
              type="button"
              onClick={onBack}
              aria-label={t('common.back')}
              className="grid h-[26px] w-[26px] shrink-0 place-items-center rounded-md text-ink-3 transition-all hover:bg-surface-3 hover:text-ink active:scale-95 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand"
            >
              <ArrowLeft className="h-4 w-4" aria-hidden="true" />
            </button>
          )}
          {/* 副标题与标题固定 16px 间距：作为外层 flex 项时，间距会被更宽的面包屑撑开。
              窄屏放不下时副标题折到下一行（从标题左缘起排），不挤压标题 */}
          <div className="flex min-w-0 flex-wrap items-baseline gap-x-4 gap-y-1">
            <h1 className="shrink-0 whitespace-nowrap text-[20px] font-semibold leading-[1.2] tracking-[-.025em] text-ink">{title}</h1>
            {note && <p className="min-w-0 max-md:truncate text-[12px] text-ink-3">{note}</p>}
          </div>
        </div>
      </div>
      {actions && <div className="ml-auto flex flex-wrap items-center justify-end gap-2">{actions}</div>}
    </div>
  )
}
