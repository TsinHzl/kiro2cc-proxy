// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useRef } from 'react'
import { ChevronsRight, Loader2, MessageSquarePlus, Pencil, Pin, PinOff, Search, Trash2, X } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { formatMonthDayTime } from '@/lib/locale'
import { cn } from '@/lib/utils'
import type { ChatSessionMeta, ChatSessionSearchHit } from '@/types/api'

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
  /** 搜索面板是否展开 */
  searchOpen: boolean
  onSearchOpenChange: (open: boolean) => void
  searchQuery: string
  onSearchQueryChange: (value: string) => void
  /** 搜索结果（后端按标题 + 正文匹配）；null = 尚未搜索 */
  searchResults: ChatSessionSearchHit[] | null
  searchLoading: boolean
  searchError: string
}

/** 历史对话列表：切换、置顶、重命名、删除单个会话、清空全部；支持按标题与正文搜索 */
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
  searchOpen,
  onSearchOpenChange,
  searchQuery,
  onSearchQueryChange,
  searchResults,
  searchLoading,
  searchError,
}: SessionsSidebarProps) {
  const { t } = useTranslation()
  const list = sessions ?? []
  const searchInputRef = useRef<HTMLInputElement>(null)

  // 展开搜索时自动聚焦，收起时清空关键词（清空由父组件在关闭时处理）
  useEffect(() => {
    if (!searchOpen) return
    // 等展开动画结束再聚焦：36px 宽度下光标与输入内容会被裁掉
    const timer = window.setTimeout(() => searchInputRef.current?.focus(), 200)
    return () => window.clearTimeout(timer)
  }, [searchOpen])

  /** 搜索态下列表换为命中项；同一会话多条正文命中时逐条展示片段 */
  const searching = searchOpen && searchQuery.trim() !== ''
  const hits = searchResults ?? []

  return (
    <aside
      className={`flex h-full min-h-0 w-64 shrink-0 flex-col border-r-[0.5px] border-hairline max-md:bg-surface-2 md:w-56 ${className}`}
    >
      <div className="flex shrink-0 items-center gap-2 p-3">
        {/* 左侧互斥区：常态显示「新对话 + 搜索按钮」，展开时搜索框从搜索按钮位置向左撑满 */}
        <div className="relative flex min-w-0 flex-1 items-center">
          <div
            className={cn(
              'flex w-full items-center gap-2 transition-opacity duration-150',
              searchOpen && 'pointer-events-none opacity-0'
            )}
          >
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
              onClick={() => onSearchOpenChange(!searchOpen)}
              title={t('playground.searchChats')}
              aria-label={t('playground.searchChats')}
              aria-pressed={searchOpen}
              className="grid size-9 shrink-0 place-items-center rounded-lg text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink"
            >
              <Search className="size-4" />
            </button>
          </div>
          {/* 宽度从 36px（按钮尺寸）展开到整行：收起时右对齐，视觉上从按钮原位长出 */}
          <div
            className={cn(
              'absolute inset-y-0 right-0 overflow-hidden transition-[width,opacity] duration-200 ease-out motion-reduce:transition-none',
              searchOpen ? 'w-full opacity-100' : 'pointer-events-none w-9 opacity-0'
            )}
          >
            <label className="flex h-9 w-full items-center gap-[7px] rounded-lg border-[0.5px] border-hairline-2 bg-transparent px-2.5 text-ink-3 transition-colors focus-within:border-brand">
              <Search className="size-[14px] shrink-0" />
              <input
                ref={searchInputRef}
                value={searchQuery}
                onChange={(e) => onSearchQueryChange(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Escape') onSearchOpenChange(false)
                }}
                placeholder={t('playground.searchPlaceholder')}
                aria-label={t('playground.searchPlaceholder')}
                className="w-full border-0 bg-transparent text-[12.5px] text-ink outline-none placeholder:text-ink-3"
              />
              {searchLoading && <Loader2 className="size-[13px] shrink-0 animate-spin" />}
              {searchQuery !== '' && (
                <button
                  type="button"
                  onClick={() => onSearchQueryChange('')}
                  title={t('playground.searchClear')}
                  aria-label={t('playground.searchClear')}
                  className="grid size-[16px] shrink-0 place-items-center rounded-full bg-surface-3 text-ink-3 transition-colors hover:text-ink"
                >
                  <X className="size-[12px]" />
                </button>
              )}
              {/* 收起入口：展开后原搜索按钮被隐藏，必须留一个可见的关闭按钮 */}
              <button
                type="button"
                onClick={() => onSearchOpenChange(false)}
                title={t('playground.searchClose')}
                aria-label={t('playground.searchClose')}
                className="grid size-[18px] shrink-0 place-items-center rounded-md text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink"
              >
                <ChevronsRight className="size-[14px]" />
              </button>
            </label>
          </div>
        </div>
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
        {searching ? t('playground.searchResults') : t('playground.history')}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
        {searching ? (
          searchError !== '' ? (
            <p className="px-2 py-6 text-center text-[12px] leading-relaxed text-danger">{searchError}</p>
          ) : searchLoading && hits.length === 0 ? (
            <div className="grid place-items-center py-8 text-ink-3">
              <Loader2 className="size-4 animate-spin" />
            </div>
          ) : hits.length === 0 ? (
            <p className="px-2 py-6 text-center text-[12px] leading-relaxed text-ink-3">
              {t('playground.searchEmpty')}
            </p>
          ) : (
            <ul className="space-y-0.5">
              {hits.map((hit, index) => {
                const active = hit.id === activeId
                return (
                  <li key={`${hit.id}-${index}`}>
                    <button
                      type="button"
                      onClick={() => onSelect(hit.id)}
                      disabled={locked && !active}
                      aria-current={active || undefined}
                      className={cn(
                        'block w-full rounded-[9px] px-3 py-2 text-left transition-all disabled:pointer-events-none disabled:opacity-60',
                        active
                          ? 'bg-brand-soft shadow-[inset_0_0_0_0.5px_var(--brand-line)]'
                          : 'hover:bg-[color-mix(in_srgb,var(--brand-soft)_45%,transparent)]'
                      )}
                    >
                      <div
                        className={cn(
                          'flex items-center gap-1.5 text-[13px]',
                          active || hit.pinned ? 'font-semibold' : '',
                          hit.pinned ? 'text-brand' : active ? 'text-ink' : 'text-ink-2'
                        )}
                      >
                        {hit.pinned && <Pin className="size-3 shrink-0 text-brand" aria-hidden="true" />}
                        <span className="truncate">{hit.title || t('playground.untitled')}</span>
                      </div>
                      <div className="mt-0.5 truncate text-[11px] text-ink-3">
                        {formatMonthDayTime(hit.updatedAt)} ·{' '}
                        {t('playground.messageCount', { count: hit.messageCount })}
                      </div>
                      {hit.matched === 'content' && hit.snippet !== '' && (
                        <div className="mt-1 line-clamp-2 text-[11px] leading-[1.5] text-ink-2">
                          <HighlightedSnippet
                            snippet={hit.snippet}
                            start={hit.snippetStart}
                            len={hit.snippetLen}
                          />
                        </div>
                      )}
                    </button>
                  </li>
                )
              })}
            </ul>
          )
        ) : isLoading && list.length === 0 ? (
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

/** 命中片段：按后端给出的字符下标与长度切分并高亮，不使用 innerHTML */
function HighlightedSnippet({
  snippet,
  start,
  len,
}: {
  snippet: string
  start: number | null
  len: number | null
}) {
  const chars = Array.from(snippet)
  if (start === null || len === null || start >= chars.length) return <>{snippet}</>
  const end = Math.min(start + len, chars.length)
  return (
    <>
      {chars.slice(0, start).join('')}
      <mark className="rounded-[2px] bg-brand-soft px-[1px] font-medium text-brand">
        {chars.slice(start, end).join('')}
      </mark>
      {chars.slice(end).join('')}
    </>
  )
}
