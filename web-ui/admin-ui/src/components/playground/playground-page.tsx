// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useCallback, useEffect, useMemo, useState } from 'react'
import { Loader2, PanelLeft, Pencil, Pin, PinOff, RefreshCw } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { readStoredChatSidebarOpen, SIDEBAR_MOTION_BASE, writeStoredChatSidebarOpen } from '@/components/dashboard/panel-constants'
import { PageHead } from '@/components/page-head'
import { Button } from '@/components/ui/button'
import { confirmDialog } from '@/components/ui/confirm-dialog'
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { hasMixedBindings, isCodexOnly, useApiKeys, useChatSessions, useCredentials, usePlaygroundModels, useUiPreferences, useUpdateUiPreferences } from '@/hooks/use-credentials'
import { toast } from '@/lib/toast'
import { extractErrorMessage } from '@/lib/utils'
import { searchChatSessions } from '@/api/credentials'
import type { ChatSessionMeta, ChatSessionSearchHit } from '@/types/api'
import { Composer } from './composer'
import { MessageList } from './message-list'
import { SessionsSidebar } from './sessions-sidebar'
import { normalizeEffort, type Effort } from './types'
import { usePlayground } from './use-playground'

/** 与 Tailwind 的 md 断点一致：窄屏下历史列表以浮层形式出现，默认收起 */
const DESKTOP_QUERY = '(min-width: 768px)'

/** 搜索输入防抖（毫秒）：正文扫描需读会话文件，避免逐字符请求 */
const SEARCH_DEBOUNCE_MS = 300
/** 与后端 MAX_SEARCH_QUERY_CHARS 保持一致（超出部分后端会截断） */
const MAX_SEARCH_QUERY_CHARS = 100

/** 对话页：用所选子 API Key 调用本代理的 /v1/messages，在线试用各模型与思考力度；会话保存在后端 */
export function PlaygroundPage() {
  const { t } = useTranslation()
  const {
    messages,
    config,
    isGenerating,
    loading,
    activeId,
    viewKey,
    send,
    regenerate,
    stop,
    startNew,
    selectSession,
    reloadSession,
    deleteSession,
    clearSessions,
    renameSession,
    togglePinSession,
    updateConfig,
  } = usePlayground()
  const { data: apiKeys } = useApiKeys()
  const { data: credentials } = useCredentials()
  const { data: sessions, isLoading: sessionsLoading } = useChatSessions()
  const { data: uiPreferences } = useUiPreferences()
  const { mutate: saveUiPreferences } = useUpdateUiPreferences()
  const [sidebarOpen, setSidebarOpen] = useState(() =>
    window.matchMedia(DESKTOP_QUERY).matches
      ? (uiPreferences?.chatSidebarOpen ?? readStoredChatSidebarOpen())
      : false,
  )

  // 桌面端同步服务端持久化的对话侧边栏状态；窄屏始终作为浮层默认收起，不覆盖服务端值
  useEffect(() => {
    if (!uiPreferences) return
    writeStoredChatSidebarOpen(uiPreferences.chatSidebarOpen)
    if (window.matchMedia(DESKTOP_QUERY).matches) {
      setSidebarOpen(uiPreferences.chatSidebarOpen)
    }
  }, [uiPreferences?.chatSidebarOpen])

  useEffect(() => {
    const mql = window.matchMedia(DESKTOP_QUERY)
    const onChange = (e: MediaQueryListEvent) => {
      setSidebarOpen(e.matches ? readStoredChatSidebarOpen() : false)
    }
    mql.addEventListener('change', onChange)
    return () => mql.removeEventListener('change', onChange)
  }, [])

  /**
   * Codex 专用 Key 不依赖 Kiro 账号；无可用模型时保持所选 Key 并禁止发送。
   * 未绑定只用 Kiro 全局池；旧混绑 Key 修正前不可用。
   * 账号数据尚未加载时先视为可用，避免启动瞬间把所有 Key 置灰。
   */
  const keyOptions = useMemo(() => {
    const keys = (apiKeys ?? []).filter((k) => k.enabled)
    if (!credentials) return keys.map((k) => ({ ...k, usable: !hasMixedBindings(k) }))
    const byId = new Map(credentials.credentials.map((c) => [c.id, c]))
    const anyEnabled = credentials.credentials.some((c) => !c.disabled)
    return keys.map((k) => {
      if (hasMixedBindings(k)) return { ...k, usable: false }
      if (isCodexOnly(k)) return { ...k, usable: true }
      const bound = k.boundCredentialIds ?? []
      const usable =
        bound.length === 0
          ? anyEnabled
          : bound.some((id) => {
              const credential = byId.get(id)
              return credential !== undefined && !credential.disabled
            })
      return { ...k, usable }
    })
  }, [apiKeys, credentials])
  const activeKey = keyOptions.find((k) =>
    k.usable && (config.keyId === null || k.id === config.keyId)
  ) ?? null
  const needsReselection = activeKey === null && keyOptions.some(k => k.usable)
  const {
    models: modelItems,
    isPending: modelsLoading,
    isError: modelsError,
    refetch: refetchModels,
  } = usePlaygroundModels(activeKey)
  const modelIds = modelItems.map((m) => m.id)
  // 已保存的模型不在当前 Key 的列表时回退；只做派生，不回写配置
  const model = modelIds.includes(config.model) ? config.model : (modelIds[0] ?? '')

  const effort: Effort = normalizeEffort(model, config.effort)
  const webSearch = config.webSearch
  const runOptions = { apiKey: activeKey?.key ?? null, model, effort, webSearch }
  const canChat = activeKey !== null && model !== '' && !loading

  const activeSession = sessions?.find((s) => s.id === activeId)
  const activeTitle = activeSession?.title
  const activePinned = Boolean(activeSession?.pinned)

  const handleRegenerate = useCallback(
    () => {
      if (canChat) regenerate({ apiKey: activeKey?.key ?? null, model, effort, webSearch })
    },
    [canChat, regenerate, activeKey?.key, model, effort, webSearch],
  )

  /** 窄屏下选择完成后收起浮层，露出对话 */
  const closeOverlay = () => {
    if (!window.matchMedia(DESKTOP_QUERY).matches) setSidebarOpen(false)
  }

  // ---- 会话搜索 ----
  const [searchOpen, setSearchOpen] = useState(false)
  const [searchQuery, setSearchQuery] = useState('')
  const [searchResults, setSearchResults] = useState<ChatSessionSearchHit[] | null>(null)
  const [searchLoading, setSearchLoading] = useState(false)
  const [searchError, setSearchError] = useState('')

  // 输入防抖后再请求：正文扫描要读磁盘，逐字符发请求会把 IO 放大
  const trimmedSearchQuery = searchQuery.trim()
  useEffect(() => {
    if (!searchOpen || trimmedSearchQuery === '') {
      setSearchResults(null)
      setSearchLoading(false)
      setSearchError('')
      return
    }
    if (Array.from(trimmedSearchQuery).length > MAX_SEARCH_QUERY_CHARS) {
      setSearchResults([])
      setSearchLoading(false)
      setSearchError(t('playground.searchTooLong', { count: MAX_SEARCH_QUERY_CHARS }))
      return
    }
    const controller = new AbortController()
    // 切换关键词时先清空上一轮结果与错误，避免防抖/请求期间展示旧命中
    setSearchResults(null)
    setSearchError('')
    setSearchLoading(true)
    const timer = window.setTimeout(() => {
      searchChatSessions(trimmedSearchQuery, controller.signal)
        .then((hits) => {
          if (controller.signal.aborted) return
          setSearchResults(hits)
          setSearchError('')
        })
        .catch((e) => {
          if (controller.signal.aborted) return
          setSearchResults([])
          setSearchError(extractErrorMessage(e))
        })
        .finally(() => {
          if (!controller.signal.aborted) setSearchLoading(false)
        })
    }, SEARCH_DEBOUNCE_MS)
    return () => {
      controller.abort()
      window.clearTimeout(timer)
    }
    // sessions 在删除 / 清空 / 重命名后引用变化 → 重搜，避免命中列表残留已删除会话；
    // 只依赖 trim 后的关键词，首尾空白变化不再触发全量扫描
  }, [searchOpen, trimmedSearchQuery, sessions, t])

  /** 关闭搜索面板时清空关键词与结果，下次打开是干净状态 */
  const handleSearchOpenChange = (open: boolean) => {
    setSearchOpen(open)
    if (!open) {
      setSearchQuery('')
      setSearchResults(null)
      setSearchError('')
    }
  }

  const handleSelect = (id: string) => {
    selectSession(id)
    closeOverlay()
  }

  const handleNew = () => {
    startNew()
    closeOverlay()
  }

  const handleDelete = async (session: ChatSessionMeta) => {
    const name = session.title || t('playground.untitled')
    if (await confirmDialog(t('playground.confirmDelete', { title: name }))) await deleteSession(session.id)
  }

  const handleClearAll = async () => {
    if (await confirmDialog(t('playground.confirmClearAll'))) await clearSessions()
  }

  const handleTogglePin = (session: { id: string; pinned?: boolean }) => {
    void togglePinSession(session.id, !session.pinned)
  }

  const [renamingTarget, setRenamingTarget] = useState<{ id: string; title: string } | null>(null)
  const [titleDraft, setTitleDraft] = useState('')
  const [renaming, setRenaming] = useState(false)

  const openRenameDialog = (target: { id: string; title: string }) => {
    setRenamingTarget({ id: target.id, title: target.title })
    setTitleDraft(target.title)
  }

  const handleConfirmRename = async () => {
    if (!renamingTarget || renaming) return
    const nextTitle = titleDraft.trim()
    if (nextTitle === renamingTarget.title.trim()) {
      setRenamingTarget(null)
      return
    }
    setRenaming(true)
    const ok = await renameSession(renamingTarget.id, nextTitle)
    setRenaming(false)
    if (ok) setRenamingTarget(null)
  }

  return (
    <div className="flex h-[calc(100dvh-56px)] min-h-[420px] flex-col max-md:h-[calc(100dvh-82px)]">
      <PageHead
        crumb={[t('dashboard.navMain'), t('playground.title')]}
        title={t('playground.title')}
        note={t('playground.headNote')}
      />

      <div className="relative flex min-h-0 flex-1 overflow-hidden rounded-[14px] border-[0.5px] border-hairline bg-chat-canvas shadow-hair">
        {/* 窄屏浮层的点击遮罩：淡入淡出，收起时不拦截点击 */}
        <div
          aria-hidden
          onClick={() => setSidebarOpen(false)}
          className={`absolute inset-0 z-10 bg-black/30 transition-[opacity,visibility] ${SIDEBAR_MOTION_BASE} md:hidden ${
            sidebarOpen ? 'visible opacity-100' : 'pointer-events-none invisible opacity-0'
          }`}
        />
        {/*
          始终挂载，用样式做动画：桌面端宽度 14rem ↔ 0（内层固定宽度，内容不会随之重排），
          窄屏端整体平移滑入 / 滑出。invisible 的 visibility 会在动画结束时才生效，
          收起后既不可见也不会被 Tab 聚焦到。
        */}
        <div
          className={`shrink-0 overflow-hidden transition-[width,transform,visibility] ${SIDEBAR_MOTION_BASE} max-md:absolute max-md:inset-y-0 max-md:left-0 max-md:z-20 max-md:w-64 ${
            sidebarOpen
              ? 'visible md:w-56 max-md:shadow-panel'
              : 'invisible md:w-0 max-md:-translate-x-full'
          }`}
        >
          <SessionsSidebar
            sessions={sessions}
            isLoading={sessionsLoading}
            activeId={activeId}
            locked={isGenerating}
            className={`md:transition-[opacity,transform] ${SIDEBAR_MOTION_BASE} ${
              sidebarOpen ? 'md:translate-x-0 md:opacity-100' : 'md:-translate-x-3 md:opacity-0'
            }`}
            onNew={handleNew}
            onSelect={handleSelect}
            onTogglePin={handleTogglePin}
            onRename={openRenameDialog}
            onDelete={handleDelete}
            onClearAll={handleClearAll}
            searchOpen={searchOpen}
            onSearchOpenChange={handleSearchOpenChange}
            searchQuery={searchQuery}
            onSearchQueryChange={setSearchQuery}
            searchResults={searchResults}
            searchLoading={searchLoading}
            searchError={searchError}
          />
        </div>

        <div className="flex min-w-0 flex-1 flex-col">
          <div className="flex h-11 shrink-0 items-center gap-2 border-b-[0.5px] border-hairline px-3">
            <button
              type="button"
              onClick={() => {
                const prev = sidebarOpen
                const next = !prev
                setSidebarOpen(next)
                if (window.matchMedia(DESKTOP_QUERY).matches) {
                  writeStoredChatSidebarOpen(next)
                  saveUiPreferences(
                    { chatSidebarOpen: next },
                    {
                      onError: (err) => {
                        setSidebarOpen(prev)
                        writeStoredChatSidebarOpen(prev)
                        toast.error(t('credentials.toastOpFailed', { message: extractErrorMessage(err) }))
                      },
                    },
                  )
                }
              }}
              title={t('playground.toggleHistory')}
              aria-label={t('playground.toggleHistory')}
              aria-pressed={sidebarOpen}
              className="grid size-8 shrink-0 place-items-center rounded-md text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink aria-pressed:text-ink"
            >
              <PanelLeft className="size-4" />
            </button>
            <div className="flex min-w-0 flex-1 items-center gap-1">
              <span className="truncate text-[13px] font-semibold text-ink">
                {activeId ? activeTitle || t('playground.untitled') : t('playground.newChat')}
              </span>
              {activeSession && (
                <>
                  <button
                    type="button"
                    onClick={() => openRenameDialog({ id: activeSession.id, title: activeSession.title })}
                    title={t('playground.editTitle')}
                    aria-label={t('playground.editTitle')}
                    className="grid size-7 shrink-0 place-items-center rounded-md text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink"
                  >
                    <Pencil className="size-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={() => handleTogglePin(activeSession)}
                    title={t(activePinned ? 'playground.unpinSession' : 'playground.pinSession')}
                    aria-label={t(activePinned ? 'playground.unpinSession' : 'playground.pinSession')}
                    aria-pressed={activePinned}
                    className={`grid size-7 shrink-0 place-items-center rounded-md transition-colors hover:bg-surface-3 ${
                      activePinned ? 'text-brand hover:text-brand' : 'text-ink-3 hover:text-ink'
                    }`}
                  >
                    {activePinned ? <PinOff className="size-3.5" /> : <Pin className="size-3.5" />}
                  </button>
                  <button
                    type="button"
                    onClick={reloadSession}
                    disabled={isGenerating}
                    title={t('playground.reloadSession')}
                    aria-label={t('playground.reloadSession')}
                    className="grid size-7 shrink-0 place-items-center rounded-md text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink disabled:pointer-events-none disabled:opacity-50"
                  >
                    <RefreshCw className="size-3.5" />
                  </button>
                </>
              )}
            </div>
          </div>

          {loading ? (
            <div className="grid min-h-0 flex-1 place-items-center text-ink-3">
              <Loader2 className="size-5 animate-spin" />
            </div>
          ) : (
            <MessageList
              key={viewKey}
              messages={messages}
              isGenerating={isGenerating}
              emptyHint={activeKey ? t('playground.emptyHint') : t(needsReselection ? 'playground.reselectKey' : 'playground.noKeyHint')}
              onRegenerate={handleRegenerate}
            />
          )}

          <div className="mx-auto w-full shrink-0 px-4 pb-4 md:w-[95%] md:px-0">
            {(modelsLoading || modelsError) && (
              <div role="status" className="mb-2 flex items-center gap-2 text-xs text-ink-3">
                <span>{t(modelsLoading ? 'common.loading' : 'common.loadFailed')}</span>
                {modelsError && !modelsLoading && (
                  <button type="button" className="underline" onClick={() => void refetchModels()}>
                    {t('common.retry')}
                  </button>
                )}
              </div>
            )}
            <Composer
              keys={keyOptions}
              keyId={activeKey?.id ?? null}
              needsReselection={needsReselection}
              models={modelItems}
              modelsLoading={modelsLoading}
              model={model}
              effort={effort}
              webSearch={webSearch}
              isGenerating={isGenerating}
              sendDisabled={!canChat}
              onKeyChange={(value) => updateConfig('keyId', value)}
              onModelChange={(value) => updateConfig('model', value)}
              onEffortChange={(value) => updateConfig('effort', value)}
              onWebSearchChange={(value) => updateConfig('webSearch', value)}
              onSend={(text, attachments) => send(text, runOptions, attachments)}
              onStop={stop}
            />
          </div>
        </div>
      </div>

      <Dialog
        open={renamingTarget !== null}
        onOpenChange={(open) => {
          if (!open && !renaming) setRenamingTarget(null)
        }}
      >
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('playground.editTitle')}</DialogTitle>
          </DialogHeader>
          <form
            onSubmit={(e) => {
              e.preventDefault()
              void handleConfirmRename()
            }}
            className="space-y-4"
          >
            <Input
              value={titleDraft}
              onChange={(e) => setTitleDraft(e.target.value)}
              placeholder={t('playground.editTitlePlaceholder')}
              maxLength={120}
              autoFocus
              disabled={renaming}
            />
            <DialogFooter className="gap-2 sm:gap-0">
              <Button
                type="button"
                variant="outline"
                disabled={renaming}
                onClick={() => setRenamingTarget(null)}
              >
                {t('common.cancel')}
              </Button>
              <Button type="submit" disabled={renaming}>
                {t('common.save')}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  )
}
