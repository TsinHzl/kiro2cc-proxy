// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { Loader2, MessageSquarePlus, Pencil, Pin, PinOff, Trash2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { formatMonthDayTime } from '@/lib/locale'
import type { ChatSessionMeta } from '@/types/api'

interface SessionsSidebarProps {
  sessions: ChatSessionMeta[] | undefined
  isLoading: boolean
  activeId: string | null
  /** 当前正在生成：禁止切换 / 新建 / 删除当前会话，避免生成结果落到别的会话里 */
  locked: boolean
  className?: string
  onNew: () => void
  onSelect: (id: string) => void
  onTogglePin: (session: ChatSessionMeta) => void
  onRename: (session: ChatSessionMeta) => void
  onDelete: (session: ChatSessionMeta) => void
  onClearAll: () => void
}

/** 历史对话列表：切换、置顶、重命名、删除单个会话、清空全部 */
export function SessionsSidebar({
  sessions,
  isLoading,
  activeId,
  locked,
  className = '',
  onNew,
  onSelect,
  onTogglePin,
  onRename,
  onDelete,
  onClearAll,
}: SessionsSidebarProps) {
  const { t } = useTranslation()
  const list = sessions ?? []

  return (
    <aside className={`flex h-full min-h-0 w-64 shrink-0 flex-col border-r-[0.5px] border-hairline max-md:bg-surface-2 md:w-56 ${className}`}>
      <div className="flex shrink-0 items-center gap-2 p-3">
        <button
          type="button"
          onClick={onNew}
          disabled={locked}
          className="inline-flex h-9 min-w-0 flex-1 items-center justify-center gap-1.5 rounded-lg border-[0.5px] border-hairline-2 bg-transparent text-[12.5px] font-medium text-ink-2 transition-colors hover:bg-[color-mix(in_srgb,var(--surface-3)_40%,transparent)] hover:text-ink disabled:pointer-events-none disabled:opacity-50"
        >
          <MessageSquarePlus className="size-4 shrink-0" />
          <span className="truncate">{t('playground.newChat')}</span>
        </button>
        <button
          type="button"
          onClick={onClearAll}
          disabled={locked || list.length === 0}
          title={t('playground.clearAll')}
          aria-label={t('playground.clearAll')}
          className="grid size-9 shrink-0 place-items-center rounded-lg text-ink-3 transition-colors hover:bg-surface-3 hover:text-danger disabled:pointer-events-none disabled:opacity-40"
        >
          <Trash2 className="size-4" />
        </button>
      </div>

      <div className="px-4 pb-1.5 text-[10.5px] font-semibold tracking-[.04em] text-ink-3">
        {t('playground.history')}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
        {isLoading && list.length === 0 ? (
          <div className="grid place-items-center py-8 text-ink-3">
            <Loader2 className="size-4 animate-spin" />
          </div>
        ) : list.length === 0 ? (
          <p className="px-2 py-6 text-center text-[12px] leading-relaxed text-ink-3">{t('playground.historyEmpty')}</p>
        ) : (
          <ul className="space-y-0.5">
            {list.map((session) => {
              const active = session.id === activeId
              // 生成中只允许删除其他会话；当前会话要先停止生成
              const deleteDisabled = locked && active
              return (
                <li key={session.id} className="group relative">
                  <button
                    type="button"
                    onClick={() => onSelect(session.id)}
                    disabled={locked && !active}
                    aria-current={active || undefined}
                    className={`block w-full rounded-[9px] py-2 pl-3 pr-3 text-left transition-all group-focus-within:pr-[82px] group-hover:pr-[82px] disabled:pointer-events-none disabled:opacity-60 max-md:pr-[82px] ${
                      active ? 'bg-brand-soft shadow-[inset_0_0_0_0.5px_var(--brand-line)]' : 'hover:bg-[color-mix(in_srgb,var(--brand-soft)_45%,transparent)]'
                    }`}
                  >
                    <div
                      className={`flex items-center gap-1.5 text-[13px] ${
                        active || session.pinned ? 'font-semibold' : ''
                      } ${session.pinned ? 'text-brand' : active ? 'text-ink' : 'text-ink-2'}`}
                    >
                      {session.pinned && (
                        <Pin
                          className="size-3 shrink-0 text-brand"
                          aria-hidden="true"
                        />
                      )}
                      <span className="truncate">{session.title || t('playground.untitled')}</span>
                    </div>
                    <div className="mt-0.5 truncate text-[11px] text-ink-3">
                      {formatMonthDayTime(session.updatedAt)} · {t('playground.messageCount', { count: session.messageCount })}
                    </div>
                  </button>
                  <div className="absolute right-1.5 top-1/2 flex -translate-y-1/2 items-center opacity-0 transition-opacity focus-within:opacity-100 group-hover:opacity-100 max-md:opacity-100">
                    <button
                      type="button"
                      onClick={() => onTogglePin(session)}
                      title={t(session.pinned ? 'playground.unpinSession' : 'playground.pinSession')}
                      aria-label={t(session.pinned ? 'playground.unpinSession' : 'playground.pinSession')}
                      aria-pressed={Boolean(session.pinned)}
                      className={`grid size-6 place-items-center rounded-md transition-colors hover:bg-surface ${
                        session.pinned ? 'text-brand hover:text-brand' : 'text-ink-3 hover:text-ink'
                      }`}
                    >
                      {session.pinned ? <PinOff className="size-3.5" /> : <Pin className="size-3.5" />}
                    </button>
                    <button
                      type="button"
                      onClick={() => onRename(session)}
                      title={t('playground.editTitle')}
                      aria-label={t('playground.editTitle')}
                      className="grid size-6 place-items-center rounded-md text-ink-3 transition-colors hover:bg-surface hover:text-ink"
                    >
                      <Pencil className="size-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={() => onDelete(session)}
                      disabled={deleteDisabled}
                      title={t('playground.deleteSession')}
                      aria-label={t('playground.deleteSession')}
                      className="grid size-6 place-items-center rounded-md text-ink-3 transition-colors hover:bg-surface hover:text-danger disabled:pointer-events-none disabled:opacity-30"
                    >
                      <Trash2 className="size-3.5" />
                    </button>
                  </div>
                </li>
              )
            })}
          </ul>
        )}
      </div>
    </aside>
  )
}
