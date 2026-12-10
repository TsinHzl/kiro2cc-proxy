// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useCallback, useEffect, useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import {
  clearChatSessions,
  createChatSession,
  deleteChatSession,
  getChatSession,
  renameChatSession,
  setChatSessionPinned,
  updateChatSession,
} from '@/api/credentials'
import { CHAT_SESSIONS_KEY } from '@/hooks/use-credentials'
import { newId } from '@/lib/id'
import { toast } from '@/lib/toast'
import { extractErrorMessage } from '@/lib/utils'
import { streamMessage } from './stream'
import { normalizeMessages, settleSearches } from './history'
import { createTypewriter, type Typewriter } from './typewriter'
import {
  EFFORT_OPTIONS,
  type ApiContentBlock,
  type ApiMessage,
  type Attachment,
  type ChatMessage,
  type Effort,
  type PlaygroundConfig,
  type WebSearchCall,
} from './types'

/** 模型 / 思考力度 / Key 的选择仍存浏览器本地；会话本身存后端 */
const CONFIG_KEY = 'playground:v1:config'
/** 当前打开的会话 ID，刷新后据此恢复 */
const ACTIVE_KEY = 'playground:v2:active'
/** 旧版本把单个对话存在 localStorage，首次加载时迁移成一个后端会话 */
const LEGACY_MESSAGES_KEY = 'playground:v1:messages'
const TITLE_MAX_CHARS = 40

const DEFAULT_CONFIG: PlaygroundConfig = { model: '', effort: 'off', keyId: null, webSearch: true }

/** 页面重建时复用的展示快照：id 为当前展示所属会话，messages 为其消息 */
type SessionSnapshot = { id: string | null; messages: ChatMessage[] }

/**
 * 页面切到别的 tab 再切回时 PlaygroundPage 会卸载重建。把最近一次展示的会话
 * 快照留在模块级：切回时直接复用，避免重新请求消息并闪一次加载态。
 * 仅当快照 id 与本地记录的上次打开会话一致时生效；首次进入 / 换过会话仍走正常加载。
 *
 * 已知取舍：复用时不校验后端是否有更新。消息写入走后端 PUT、不落 localStorage，
 * 前端无法在不新增接口的前提下判断新鲜度；因此在多浏览器 tab 同时编辑同一会话时，
 * 切回可能短暂展示本 tab 的旧快照（在该 tab 内继续发送时会以本 tab 的 messages
 * 整体覆盖后端，与既有保存语义一致）。单 tab 内切页无此问题。
 */
let displayedSnapshot: SessionSnapshot | null = null

/** 取可复用的快照；旧版本地对话尚未迁移时不复用，让首屏迁移逻辑照常执行 */
function restoreSnapshot(): SessionSnapshot | null {
  if (displayedSnapshot === null || displayedSnapshot.id !== readActiveId()) return null
  if (readLegacyMessages().length > 0) return null
  return displayedSnapshot
}

function readLegacyMessages(): ChatMessage[] {
  try {
    return normalizeMessages(JSON.parse(localStorage.getItem(LEGACY_MESSAGES_KEY) ?? '[]'))
  } catch {
    return []
  }
}

function readActiveId(): string | null {
  try {
    return localStorage.getItem(ACTIVE_KEY)
  } catch {
    return null
  }
}

function writeActiveId(id: string | null): void {
  try {
    if (id) localStorage.setItem(ACTIVE_KEY, id)
    else localStorage.removeItem(ACTIVE_KEY)
  } catch {
    // 隐私模式等：恢复上次会话只是便利功能，静默放弃
  }
}

/** 会话标题取第一条用户消息的开头；只发了附件时用第一个附件的文件名 */
function deriveTitle(messages: ChatMessage[]): string {
  const firstUser = messages.find((m) => m.role === 'user')
  const first = firstUser?.content.trim() ? firstUser.content : (firstUser?.attachments?.[0]?.name ?? '')
  return Array.from(first.replace(/\s+/g, ' ').trim()).slice(0, TITLE_MAX_CHARS).join('')
}

/** 会话里最近一条回复所用的模型；没有回复或旧数据没记录模型时为 undefined */
function lastUsedModel(messages: ChatMessage[]): string | undefined {
  for (let i = messages.length - 1; i >= 0; i--) {
    const m = messages[i]
    if (m.role === 'assistant' && m.model) return m.model
  }
  return undefined
}

function loadConfig(): PlaygroundConfig {
  try {
    const parsed = JSON.parse(localStorage.getItem(CONFIG_KEY) ?? '{}') as Partial<PlaygroundConfig>
    return {
      model: typeof parsed.model === 'string' ? parsed.model : '',
      effort: EFFORT_OPTIONS.includes(parsed.effort as Effort) ? (parsed.effort as Effort) : 'off',
      keyId: typeof parsed.keyId === 'number' ? parsed.keyId : null,
      // 默认开启；只有用户在本地明确关闭过才保持关闭
      webSearch: typeof parsed.webSearch === 'boolean' ? parsed.webSearch : DEFAULT_CONFIG.webSearch,
    }
  } catch {
    return DEFAULT_CONFIG
  }
}

function persistConfig(config: PlaygroundConfig): void {
  try {
    localStorage.setItem(CONFIG_KEY, JSON.stringify(config))
  } catch {
    // 配额已满或隐私模式：本地持久化只是便利功能，静默放弃
  }
}

/** 单条消息的内容块：图片在前，文本文件随后，用户输入的文字放最后（Anthropic 推荐的顺序） */
function toContentBlocks(m: ChatMessage): ApiContentBlock[] {
  const blocks: ApiContentBlock[] = []
  const attachments = m.attachments ?? []
  for (const a of attachments) {
    if (a.kind === 'image') {
      blocks.push({ type: 'image', source: { type: 'base64', media_type: a.mediaType, data: a.data } })
    }
  }
  for (const a of attachments) {
    if (a.kind === 'text') {
      const name = a.name.replace(/"/g, "'")
      blocks.push({ type: 'text', text: `<attachment name="${name}">\n${a.data}\n</attachment>` })
    }
  }
  if (m.content.trim() !== '') blocks.push({ type: 'text', text: m.content })
  return blocks
}

/**
 * 转成 Anthropic messages：丢弃没有内容的回复（失败 / 中断且无输出），
 * 并合并相邻同角色消息 —— 上游要求 user / assistant 交替出现。
 * 只有文本的消息仍用字符串形式，与未支持附件时发出的请求一致。
 */
function toApiMessages(messages: ChatMessage[]): ApiMessage[] {
  const merged: { role: 'user' | 'assistant'; blocks: ApiContentBlock[] }[] = []
  for (const m of messages) {
    const blocks = toContentBlocks(m)
    if (blocks.length === 0) continue
    const last = merged[merged.length - 1]
    if (last && last.role === m.role) last.blocks.push(...blocks)
    else merged.push({ role: m.role, blocks })
  }
  return merged.map(({ role, blocks }) => {
    if (blocks.every((b) => b.type === 'text')) {
      return { role, content: blocks.map((b) => (b.type === 'text' ? b.text : '')).join('\n\n') }
    }
    return { role, content: blocks }
  })
}

export interface RunOptions {
  apiKey: string | null
  model: string
  /** 已按模型能力折算后的实际力度（模型不支持时应传 off） */
  effort: Effort
  /** 允许模型联网搜索 */
  webSearch: boolean
}

export function usePlayground() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  // 切 tab 回来时用模块级快照复用上次展示的会话；首次进入 / 换过会话才重新拉取
  const [initialSnapshot] = useState(restoreSnapshot)
  const [messages, setMessages] = useState<ChatMessage[]>(initialSnapshot?.messages ?? [])
  const [config, setConfig] = useState<PlaygroundConfig>(loadConfig)
  const [isGenerating, setIsGenerating] = useState(false)
  /** 切换 / 新建会话时自增，用作消息列表的 key 以重置滚动位置与折叠状态 */
  const [viewKey, setViewKey] = useState(0)
  const [activeId, setActiveIdState] = useState<string | null>(readActiveId)
  // 有待恢复的会话（上次打开的 / 旧版本本地对话）时，先显示加载态，避免闪一下空白页；快照已恢复时不置加载态
  const [loading, setLoading] = useState(
    () => initialSnapshot === null && (readActiveId() !== null || readLegacyMessages().length > 0),
  )

  const abortRef = useRef<AbortController | null>(null)
  /** 当前这轮生成的打字机队列，停止按钮据此立即放出积压 */
  const typewriterRef = useRef<Typewriter | null>(null)
  const messagesRef = useRef(messages)
  messagesRef.current = messages
  const activeIdRef = useRef(activeId)
  /**
   * 当前 messages 实际属于哪个会话，消息载入或新建成功后才赋值，恢复上次会话期间为 null。
   * 点击切换时 activeId 会先于消息乐观更新，加载失败时据此回滚到仍在显示的那个会话；
   * 恢复期间回滚到 null 即回到空白新对话，不会停在「高亮会话 X 但消息为空」的状态
   * （此时发送会用单条消息整体覆盖 X 的历史）
   */
  const displayedIdRef = useRef<string | null>(initialSnapshot?.id ?? null)
  // 同步展示快照：组件卸载后下次挂载据此直接复用当前会话内容
  useEffect(() => {
    displayedSnapshot = { id: displayedIdRef.current, messages }
  }, [messages])
  /** 每次切换 / 新建 / 删除当前会话时自增，用于丢弃过期的异步结果 */
  const epochRef = useRef(0)
  /** 保存请求串行执行，避免同一会话的多次 PUT 乱序到达 */
  const saveChainRef = useRef<Promise<unknown>>(Promise.resolve())
  /** 本地改动尚未保存到后端 */
  const dirtyRef = useRef(false)
  const initRef = useRef(false)

  useEffect(() => persistConfig(config), [config])

  const setActive = useCallback((id: string | null) => {
    activeIdRef.current = id
    setActiveIdState(id)
    writeActiveId(id)
  }, [])

  const refreshList = useCallback(
    () => queryClient.invalidateQueries({ queryKey: CHAT_SESSIONS_KEY }),
    [queryClient],
  )

  /**
   * 保存消息到后端。id 为空则新建会话（成功后若用户没有切走，则把它设为当前会话）。
   * 返回会话 ID；失败时提示并返回传入的 id。
   */
  const saveSession = useCallback(
    (id: string | null, msgs: ChatMessage[]): Promise<string | null> => {
      const epoch = epochRef.current
      const task = async (): Promise<string | null> => {
        try {
          // 排队期间前一个任务可能刚创建好会话（如首次创建未返回就离开页面）：
          // 在任务真正执行时再取当前会话 ID，同一对话不会重复建出多条记录。
          // 用户中途切走（epoch 变了）时 activeIdRef 属于别的会话，不能复用
          const targetId = id ?? (epoch === epochRef.current ? activeIdRef.current : null)
          if (targetId) {
            await updateChatSession(targetId, msgs)
            void refreshList()
            return targetId
          }
          const meta = await createChatSession(deriveTitle(msgs), msgs)
          if (epoch === epochRef.current) {
            displayedIdRef.current = meta.id
            setActive(meta.id)
          }
          void refreshList()
          return meta.id
        } catch (error) {
          toast.error(t('playground.saveFailed', { message: extractErrorMessage(error) }))
          return id
        }
      }
      const next = saveChainRef.current.then(task, task)
      saveChainRef.current = next
      return next
    },
    [refreshList, setActive, t],
  )
  const saveSessionRef = useRef(saveSession)
  saveSessionRef.current = saveSession

  /**
   * 模型选择存的是全局一份（浏览器本地），在别的会话里切换后，回到旧会话时输入框会显示成
   * 别处选的模型。载入会话时按它最近一次回复所用的模型恢复，让每个会话保持自己的模型；
   * 还没有回复的会话（含新对话）沿用当前选择。
   */
  const restoreSessionModel = useCallback((msgs: ChatMessage[]) => {
    const used = lastUsedModel(msgs)
    if (used) setConfig((prev) => (prev.model === used ? prev : { ...prev, model: used }))
  }, [])

  /**
   * 载入会话消息（不检查是否已是当前会话）。
   * 点击后立即把目标会话设为当前（侧边栏高亮、顶部标题马上切换），消息区显示加载态；
   * 加载失败时回滚到仍在显示的会话并保留当前内容
   */
  const openSession = useCallback(
    async (id: string) => {
      const epoch = ++epochRef.current
      setLoading(true)
      setActive(id)
      try {
        await saveChainRef.current // 等待上一次保存落地，避免读到旧数据
        const session = await getChatSession<ChatMessage>(id)
        if (epoch !== epochRef.current) return
        const loaded = normalizeMessages(session.messages)
        setMessages(loaded)
        restoreSessionModel(loaded)
        displayedIdRef.current = id
        setViewKey((k) => k + 1)
      } catch (error) {
        if (epoch !== epochRef.current) return
        const notFound = (error as { response?: { status?: number } })?.response?.status === 404
        if (notFound && displayedIdRef.current === id) {
          // 当前显示的会话已被删除（例如在另一个窗口）
          setMessages([])
          displayedIdRef.current = null
          setActive(null)
          void refreshList()
        } else {
          // 非 404，或 404 的目标并非已显示会话：回滚乐观切换，保留当前内容
          setActive(displayedIdRef.current)
          if (notFound) void refreshList()
          else toast.error(t('playground.loadFailed', { message: extractErrorMessage(error) }))
        }
      } finally {
        if (epoch === epochRef.current) setLoading(false)
      }
    },
    [refreshList, restoreSessionModel, setActive, t],
  )

  // 首次挂载：迁移旧版本地对话，否则恢复上次打开的会话
  useEffect(() => {
    if (initRef.current) return
    initRef.current = true
    // 快照已恢复（切 tab 回来）：消息与当前会话都在，无需再请求
    if (initialSnapshot !== null) return
    const legacy = readLegacyMessages()
    if (legacy.length > 0) {
      void (async () => {
        const id = await saveSession(null, legacy)
        // 迁移失败时本地数据保留不删，下次打开再试；本次仍然展示出来
        if (id) {
          try {
            localStorage.removeItem(LEGACY_MESSAGES_KEY)
          } catch {
            // 忽略：下次启动会再迁移一份，属于可接受的重复
          }
        }
        setMessages(legacy)
        setLoading(false)
      })()
    } else if (activeIdRef.current) {
      void openSession(activeIdRef.current)
    }
  }, [saveSession, openSession])

  // 离开页面时中止进行中的生成，并把已生成的部分保存下来
  useEffect(
    () => () => {
      if (!abortRef.current) return
      // 先放出打字机里已收到但还没显示的内容（会同步写入 messagesRef），再取快照保存
      typewriterRef.current?.flush()
      abortRef.current.abort()
      const msgs = normalizeMessages(messagesRef.current)
      // flush 放出的尾部内容可能来不及触发上面的快照 effect，这里补写一次
      displayedSnapshot = { id: displayedIdRef.current, messages: msgs }
      void saveSessionRef.current(activeIdRef.current, msgs)
    },
    [],
  )

  // 生成结束后保存最终内容。流式期间每个 token 都会改 messages，这里只在空闲时保存
  useEffect(() => {
    if (isGenerating || !dirtyRef.current) return
    dirtyRef.current = false
    void saveSession(activeIdRef.current, messages)
  }, [messages, isGenerating, saveSession])

  /**
   * 修改一条消息。基于 messagesRef 计算并同步写回它：卸载清理函数需要立刻读到
   * 最新内容（含 flush 打字机放出的部分），不能等 React 下一次渲染
   */
  const patchMessage = useCallback((id: string, patch: (m: ChatMessage) => ChatMessage) => {
    const next = messagesRef.current.map((m) => (m.id === id ? patch(m) : m))
    messagesRef.current = next
    setMessages(next)
  }, [])

  /** base 必须以 user 消息结尾；追加一条空的 assistant 消息并开始流式填充 */
  const run = useCallback(
    async (base: ChatMessage[], { apiKey, model, effort, webSearch }: RunOptions) => {
      if (!apiKey) return
      const assistant: ChatMessage = {
        id: newId(),
        role: 'assistant',
        content: '',
        status: 'streaming',
        model,
        createdAt: Date.now(),
      }
      const initial = [...base, assistant]
      messagesRef.current = initial
      setMessages(initial)

      const controller = new AbortController()
      abortRef.current = controller
      setIsGenerating(true)
      dirtyRef.current = true

      // 先把用户消息存到后端（必要时新建会话），生成中途刷新也不会丢掉提问
      if (activeIdRef.current) void saveSession(activeIdRef.current, base)
      else await saveSession(null, base)

      // 思考与正文先排队再匀速放出，上游攒成一大块下发时也呈现逐字输出
      const typewriter = createTypewriter((reasoning, text) =>
        patchMessage(assistant.id, (m) => ({
          ...m,
          ...(reasoning !== '' ? { reasoning: (m.reasoning ?? '') + reasoning } : {}),
          ...(text !== '' ? { content: m.content + text } : {}),
        })),
      )
      typewriterRef.current = typewriter

      let thinkStartedAt: number | null = null
      const closeThinking = () => {
        if (thinkStartedAt === null) return
        const elapsed = Date.now() - thinkStartedAt
        thinkStartedAt = null
        // 耗时按上游实际思考时长计，但要等排队的思考文字全部显示完才写入：
        // 界面据此判断思考结束并自动折叠
        typewriter.after(() => patchMessage(assistant.id, (m) => ({ ...m, reasoningMs: elapsed })))
      }

      try {
        await streamMessage(
          {
            apiKey,
            model,
            effort,
            webSearch,
            messages: toApiMessages(base),
            signal: controller.signal,
          },
          {
            onThinking: (delta) => {
              thinkStartedAt ??= Date.now()
              typewriter.push('reasoning', delta)
            },
            onText: (delta) => {
              closeThinking()
              typewriter.push('text', delta)
            },
            onSearchCall: (id, query) => {
              closeThinking()
              const call: WebSearchCall = { id, query, status: 'searching', results: [] }
              patchMessage(assistant.id, (m) => ({ ...m, searches: [...(m.searches ?? []), call] }))
            },
            onSearchResult: (id, results, failed) =>
              patchMessage(assistant.id, (m) => ({
                ...m,
                searches: (m.searches ?? []).map((s) =>
                  s.id === id ? { ...s, status: failed ? 'error' : 'done', results } : s,
                ),
              })),
            onUsage: ({ input, output, cached, credits }) =>
              patchMessage(assistant.id, (m) => ({
                ...m,
                usage: {
                  input: input ?? m.usage?.input ?? 0,
                  output: output ?? m.usage?.output ?? 0,
                  cached: cached ?? m.usage?.cached,
                  credits: credits ?? m.usage?.credits,
                },
              })),
          },
        )
        closeThinking()
        // 上游已发完，但排队的内容可能还没打完：等它放完再标记完成（点停止会立即放完）
        await typewriter.idle()
        patchMessage(assistant.id, (m) => settleSearches({ ...m, status: 'done' }))
      } catch (error) {
        closeThinking()
        typewriter.flush()
        const aborted = error instanceof DOMException && error.name === 'AbortError'
        patchMessage(assistant.id, (m) =>
          settleSearches({
            ...m,
            status: aborted ? 'stopped' : 'error',
            error: aborted ? undefined : error instanceof Error ? error.message : String(error),
          }),
        )
      } finally {
        if (typewriterRef.current === typewriter) typewriterRef.current = null
        if (abortRef.current === controller) {
          abortRef.current = null
          setIsGenerating(false)
        }
      }
    },
    [patchMessage, saveSession],
  )

  const send = useCallback(
    (text: string, opts: RunOptions, attachments: Attachment[] = []) => {
      const content = text.trim()
      if ((content === '' && attachments.length === 0) || abortRef.current) return
      const user: ChatMessage = {
        id: newId(),
        role: 'user',
        content,
        status: 'done',
        ...(attachments.length > 0 ? { attachments } : {}),
      }
      void run([...messagesRef.current, user], opts)
    },
    [run],
  )

  /** 丢弃最后一条用户消息之后的所有内容并重新生成 */
  const regenerate = useCallback(
    (opts: RunOptions) => {
      if (abortRef.current) return
      const current = messagesRef.current
      let lastUser = -1
      for (let i = current.length - 1; i >= 0; i--) {
        if (current[i].role === 'user') {
          lastUser = i
          break
        }
      }
      if (lastUser === -1) return
      void run(current.slice(0, lastUser + 1), opts)
    },
    [run],
  )

  const stop = useCallback(() => {
    // 先放出已收到但还在排队的内容，再中止请求
    typewriterRef.current?.flush()
    abortRef.current?.abort()
  }, [])

  /** 回到空白的新对话；已有会话保留在历史中。生成中不可用 */
  const startNew = useCallback(() => {
    if (abortRef.current) return
    epochRef.current++
    dirtyRef.current = false
    setMessages([])
    displayedIdRef.current = null
    setActive(null)
    setLoading(false)
    setViewKey((k) => k + 1)
  }, [setActive])

  const selectSession = useCallback(
    (id: string) => {
      if (abortRef.current || id === activeIdRef.current) return
      dirtyRef.current = false
      void openSession(id)
    },
    [openSession],
  )

  /** 重新加载当前会话的消息：与切换会话走同一条加载流程（等保存落地、重置视图、失败回滚） */
  const reloadSession = useCallback(() => {
    if (abortRef.current || activeIdRef.current === null) return
    dirtyRef.current = false
    void openSession(activeIdRef.current)
  }, [openSession])

  /** 删除一个会话；删除的是当前会话时回到新对话。当前会话生成中不可删除 */
  const deleteSession = useCallback(
    async (id: string) => {
      if (abortRef.current && id === activeIdRef.current) return
      try {
        await saveChainRef.current // 等待待落地的保存，避免随后到达的 PUT 命中已删除的会话
        await deleteChatSession(id)
        void refreshList()
        if (id === displayedIdRef.current) {
          startNew()
        } else if (id === activeIdRef.current) {
          // 该会话仍在加载、尚未显示：取消这次加载并撤销乐观高亮，保留已显示会话的消息
          epochRef.current++
          setLoading(false)
          setActive(displayedIdRef.current)
        }
      } catch (error) {
        toast.error(t('playground.deleteFailed', { message: extractErrorMessage(error) }))
      }
    },
    [refreshList, setActive, startNew, t],
  )

  const clearSessions = useCallback(async () => {
    if (abortRef.current) return
    try {
      await saveChainRef.current
      await clearChatSessions()
      void refreshList()
      startNew()
    } catch (error) {
      toast.error(t('playground.deleteFailed', { message: extractErrorMessage(error) }))
    }
  }, [refreshList, startNew, t])

  /** 将会话元数据变更（重命名 / 置顶）排入 saveChainRef 串行执行，避免与消息保存请求乱序覆盖 */
  const enqueueMetaTask = useCallback(
    (action: () => Promise<unknown>, errorKey: 'playground.renameFailed' | 'playground.pinFailed'): Promise<boolean> => {
      const task = async (): Promise<boolean> => {
        try {
          await action()
          void refreshList()
          return true
        } catch (error) {
          toast.error(t(errorKey, { message: extractErrorMessage(error) }))
          return false
        }
      }
      const next = saveChainRef.current.then(task, task)
      saveChainRef.current = next
      return next
    },
    [refreshList, t],
  )

  const renameSession = useCallback(
    (id: string, title: string): Promise<boolean> =>
      enqueueMetaTask(() => renameChatSession(id, title), 'playground.renameFailed'),
    [enqueueMetaTask],
  )

  const togglePinSession = useCallback(
    (id: string, pinned: boolean): Promise<boolean> =>
      enqueueMetaTask(() => setChatSessionPinned(id, pinned), 'playground.pinFailed'),
    [enqueueMetaTask],
  )

  const updateConfig = useCallback(<K extends keyof PlaygroundConfig>(key: K, value: PlaygroundConfig[K]) => {
    setConfig((prev) => ({ ...prev, [key]: value }))
  }, [])

  return {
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
  }
}
