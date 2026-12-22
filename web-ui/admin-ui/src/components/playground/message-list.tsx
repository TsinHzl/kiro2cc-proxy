// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { memo, useCallback, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import {
  AlertCircle,
  ArrowDown,
  ArrowUp,
  Brain,
  Check,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Coins,
  Copy,
  Globe,
  Loader2,
  MessageSquarePlus,
  RotateCw,
} from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Pager } from '@/components/table-kit'
import { copyToClipboard } from '@/lib/clipboard'
import { formatMonthDayTime } from '@/lib/locale'
import { toast } from '@/lib/toast'
import { AttachmentView } from './attachment-view'
import { imageDataUrl } from './attachments'
import { estimateTokens } from './estimate-tokens'
import { ImageLightbox } from './image-lightbox'
import { Markdown } from './markdown'
import type { Attachment, ChatMessage, WebSearchCall } from './types'

/** 距底部小于该值视为「正在跟随最新消息」，新内容到达时自动滚到底 */
const STICK_THRESHOLD_PX = 80

/** 每页消息条数（用户与助手消息各算一条） */
const MESSAGES_PER_PAGE = 100

/** 用户长消息默认折叠后的最大显示高度（px，约 6 行正文） */
const USER_COLLAPSED_MAX_HEIGHT_PX = 160
/** 触发用户消息默认折叠的高度阈值（px，约 8 行正文，避免只多出 1 行也折叠） */
const USER_COLLAPSE_THRESHOLD_PX = 200
/** 折叠态底部渐隐遮罩：不依赖实体底色，兼容任意主题与极光玻璃透明画布 */
const COLLAPSED_MASK_STYLE = {
  maskImage: 'linear-gradient(to bottom, black 62%, transparent 100%)',
  WebkitMaskImage: 'linear-gradient(to bottom, black 62%, transparent 100%)',
} as const

function formatSeconds(ms: number): string {
  return `${(ms / 1000).toFixed(1)}s`
}

function ActionButton({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      title={label}
      aria-label={label}
      onClick={onClick}
      className="grid size-7 place-items-center rounded-md text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink"
    >
      {children}
    </button>
  )
}

function ReasoningBlock({ message }: { message: ChatMessage }) {
  const { t } = useTranslation()
  const [open, setOpen] = useState<boolean | null>(null)
  const boxRef = useRef<HTMLDivElement>(null)
  const streaming = message.status === 'streaming'
  // reasoningMs 在思考文字全部显示完之后才会写入，所以思考期间展开、打完自动折叠；
  // 用户手动切换后以其选择为准
  const thinking = streaming && message.reasoningMs === undefined
  const isOpen = open ?? thinking

  // 思考文字逐字增长，超出框高后让框内容跟着滚到最新一行
  useLayoutEffect(() => {
    const el = boxRef.current
    if (thinking && el) el.scrollTop = el.scrollHeight
  }, [message.reasoning, thinking, isOpen])

  return (
    <div className="mb-2">
      <button
        type="button"
        onClick={() => setOpen(!isOpen)}
        aria-expanded={isOpen}
        className="inline-flex items-center gap-1.5 rounded-md py-1 text-[12px] text-ink-3 transition-colors hover:text-ink-2"
      >
        {thinking ? <Loader2 className="size-3.5 animate-spin" /> : <Brain className="size-3.5" />}
        <span>
          {thinking
            ? t('playground.thinking')
            : message.reasoningMs !== undefined
              ? t('playground.thought', { seconds: formatSeconds(message.reasoningMs) })
              : t('playground.thoughtNoTime')}
        </span>
        <ChevronRight className={`size-3 transition-transform ${isOpen ? 'rotate-90' : ''}`} />
      </button>
      {isOpen && (
        <div
          ref={boxRef}
          className="mt-1 max-h-72 overflow-y-auto whitespace-pre-wrap break-words border-l-2 border-hairline-2 pl-3 text-[12.5px] leading-[1.7] text-ink-3"
        >
          {message.reasoning}
        </div>
      )}
    </div>
  )
}

/** 只允许 http(s) 链接可点击；搜索结果来自外部网页，不能把 javascript: 之类的地址放进 href */
function isHttpUrl(url: string): boolean {
  return /^https?:\/\//i.test(url)
}

function hostOf(url: string): string {
  try {
    return new URL(url).hostname
  } catch {
    return url
  }
}

function SearchBlock({ search }: { search: WebSearchCall }) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const searching = search.status === 'searching'
  const query = search.query || '…'
  const label = searching
    ? t('playground.searching', { query })
    : t('playground.searched', { query })
  const detail =
    search.status === 'error'
      ? t('playground.searchFailed')
      : search.status === 'stopped'
        ? t('playground.searchStopped')
        : searching
          ? null
          : search.results.length === 0
            ? t('playground.searchNoResults')
            : t('playground.searchResultCount', { count: search.results.length })
  const expandable = search.results.length > 0

  return (
    <div className="mb-2">
      <button
        type="button"
        onClick={() => expandable && setOpen(!open)}
        aria-expanded={expandable ? open : undefined}
        className={`inline-flex max-w-full items-center gap-1.5 rounded-md py-1 text-[12px] text-ink-3 transition-colors ${
          expandable ? 'hover:text-ink-2' : 'cursor-default'
        }`}
      >
        {searching ? <Loader2 className="size-3.5 shrink-0 animate-spin" /> : <Globe className="size-3.5 shrink-0" />}
        <span className="min-w-0 truncate">{label}</span>
        {detail && <span className="shrink-0 text-ink-3/80">· {detail}</span>}
        {expandable && (
          <ChevronRight className={`size-3 shrink-0 transition-transform ${open ? 'rotate-90' : ''}`} />
        )}
      </button>
      {open && expandable && (
        <ul className="mt-1 max-h-72 space-y-2 overflow-y-auto border-l-2 border-hairline-2 pl-3">
          {search.results.map((r, i) => (
            <li key={`${r.url}-${i}`} className="min-w-0 text-[12.5px] leading-[1.6]">
              {r.url !== null && isHttpUrl(r.url) ? (
                <a
                  href={r.url}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="block truncate font-medium text-ink-2 hover:text-brand hover:underline"
                >
                  {r.title}
                </a>
              ) : (
                <span className="block truncate font-medium text-ink-2">{r.title}</span>
              )}
              <div className="truncate text-[11px] text-ink-3">
                {r.url === null ? t('playground.searchApiSource') : hostOf(r.url)}
              </div>
              {r.snippet && <p className="line-clamp-2 break-words text-ink-3">{r.snippet}</p>}
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

/** 用量：↓ 输入 tokens、↑ 输出 tokens、思考 tokens 估算、本条回复的 credits；含义放在悬停提示里 */
function UsageStats({ usage, reasoning }: { usage: NonNullable<ChatMessage['usage']>; reasoning?: string }) {
  const { t } = useTranslation()
  const n = (v: number) => v.toLocaleString()
  const inputTip = usage.cached
    ? t('playground.usageInputCachedTip', { total: n(usage.input), cached: n(usage.cached) })
    : t('playground.usageInputTip', { total: n(usage.input) })
  const outputTip = t('playground.usageOutputTip', { total: n(usage.output) })
  const thinkingTokens = reasoning ? estimateTokens(reasoning) : 0
  const thinkingTip = t('playground.usageThinkingTip', { total: n(thinkingTokens) })
  const creditsText = (usage.credits ?? 0).toLocaleString(undefined, {
    minimumFractionDigits: 2,
    maximumFractionDigits: 4,
  })
  const creditsTip = t('playground.usageCreditsTip', { total: creditsText })
  return (
    <>
      <span className="inline-flex shrink-0 items-center gap-0.5" title={inputTip} aria-label={inputTip}>
        <ArrowDown className="size-3" aria-hidden="true" />
        {n(usage.input)} tokens
      </span>
      <span className="inline-flex shrink-0 items-center gap-0.5" title={outputTip} aria-label={outputTip}>
        <ArrowUp className="size-3" aria-hidden="true" />
        {n(usage.output)} tokens
      </span>
      {thinkingTokens > 0 && (
        <span className="inline-flex shrink-0 items-center gap-0.5" title={thinkingTip} aria-label={thinkingTip}>
          <Brain className="size-3" aria-hidden="true" />{n(thinkingTokens)} tokens
        </span>
      )}
      {usage.credits !== undefined && (
        <span className="inline-flex shrink-0 items-center gap-0.5" title={creditsTip} aria-label={creditsTip}>
          <Coins className="size-3" aria-hidden="true" />
          {creditsText} credits
        </span>
      )}
    </>
  )
}

interface UserMessageBubbleProps {
  content: string
  copied: boolean
  onCopy: () => void
}

/** 用户长消息气泡：超出阈值默认折叠并支持点击气泡或按钮展开/收起 */
function UserMessageBubble({ content, copied, onCopy }: UserMessageBubbleProps) {
  const { t } = useTranslation()
  const boxRef = useRef<HTMLDivElement>(null)
  const [collapsible, setCollapsible] = useState<boolean | null>(null)
  const [expanded, setExpanded] = useState(false)

  useLayoutEffect(() => {
    const el = boxRef.current
    if (!el) return
    const check = () => {
      const next = el.scrollHeight > USER_COLLAPSE_THRESHOLD_PX
      setCollapsible((prev) => (prev === next ? prev : next))
    }
    check()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(check)
    ro.observe(el)
    return () => ro.disconnect()
  }, [content])

  const collapsed = collapsible === true && !expanded
  // 首次测量完成前先按阈值限制高度，避免长消息在首帧撑开滚动高度
  const clampStyle = collapsed
    ? { ...COLLAPSED_MASK_STYLE, maxHeight: USER_COLLAPSED_MAX_HEIGHT_PX }
    : collapsible === null && !expanded
      ? { maxHeight: USER_COLLAPSE_THRESHOLD_PX }
      : undefined
  const clampClass = collapsed
    ? 'overflow-hidden cursor-pointer'
    : collapsible === null && !expanded
      ? 'overflow-hidden'
      : ''

  return (
    <>
      <div
        ref={boxRef}
        onClick={() => {
          if (collapsed && !window.getSelection()?.toString()) setExpanded(true)
        }}
        style={clampStyle}
        className={`max-w-[85%] whitespace-pre-wrap break-words rounded-[16px] bg-[color-mix(in_srgb,var(--surface-3)_40%,transparent)] px-3.5 py-2.5 text-[13.5px] leading-[1.7] text-ink ${clampClass}`}
      >
        {content}
      </div>
      <div className="-mt-0.5 flex items-center gap-1.5">
        {/* 悬停或键盘聚焦时显示；触屏设备没有悬停，始终显示 */}
        <div className="flex opacity-0 transition-opacity focus-within:opacity-100 group-hover:opacity-100 [@media(hover:none)]:opacity-100">
          <ActionButton label={copied ? t('common.copied') : t('common.copy')} onClick={onCopy}>
            {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
          </ActionButton>
        </div>
        {collapsible && (
          <button
            type="button"
            onClick={() => setExpanded((v) => !v)}
            aria-expanded={expanded}
            className="inline-flex items-center gap-1 rounded-full border-[0.5px] border-hairline bg-[color-mix(in_srgb,var(--surface-3)_35%,transparent)] px-2.5 py-0.5 text-[11.5px] font-medium text-ink-2 transition-colors hover:bg-[color-mix(in_srgb,var(--surface-3)_60%,transparent)] hover:text-ink"
          >
            {expanded ? (
              <>
                <ChevronUp className="size-3" aria-hidden="true" />
                {t('playground.collapseMessage')}
              </>
            ) : (
              <>
                <ChevronDown className="size-3" aria-hidden="true" />
                {t('playground.expandMessage')}
              </>
            )}
          </button>
        )}
      </div>
    </>
  )
}

/** 「生成中」三点跳动：首次等待（尚无内容）时独占一行 */
function TypingDots({ label }: { label: string }) {
  return (
    <div role="status" aria-label={label} className="flex items-center gap-1.5 pb-4 pt-2">
      {[0, 200, 400].map((delay) => (
        <span
          key={delay}
          className="size-[7px] animate-typing-dot rounded-full bg-ink-3"
          style={{ animationDelay: `${delay}ms` }}
        />
      ))}
    </div>
  )
}

/** 流式输出中的状态胶囊：旋转圆环 + 「生成中」，上游卡住时圆环仍在转 */
function StreamingBadge({ label }: { label: string }) {
  return (
    <span
      role="status"
      aria-label={label}
      className="mt-2 inline-flex items-center gap-1.5 rounded-full border-[0.5px] border-hairline bg-[color-mix(in_srgb,var(--surface-3)_35%,transparent)] px-2.5 py-1 text-[11.5px] font-medium text-ink-2"
    >
      <Loader2 className="size-3.5 shrink-0 animate-spin text-ink-3" aria-hidden="true" />
      {label}
    </span>
  )
}

interface MessageItemProps {
  message: ChatMessage
  canRegenerate: boolean
  onRegenerate: () => void
  /** 打开整个会话图片的放大查看（按会话内图片顺序定位） */
  onPreviewImage: (attachment: Attachment) => void
}

const MessageItem = memo(function MessageItem({
  message,
  canRegenerate,
  onRegenerate,
  onPreviewImage,
}: MessageItemProps) {
  const { t } = useTranslation()
  const [copied, setCopied] = useState(false)

  const handleCopy = async () => {
    try {
      await copyToClipboard(message.content)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1500)
    } catch {
      toast.error(t('common.copyFailed'))
    }
  }

  if (message.role === 'user') {
    return (
      <div className="group flex flex-col items-end gap-2 py-2.5">
        {message.attachments && message.attachments.length > 0 && (
          <div className="flex max-w-[85%] flex-wrap justify-end gap-2">
            {message.attachments.map((a) => (
              <AttachmentView
                key={a.id}
                attachment={a}
                large
                onPreview={a.kind === 'image' ? () => onPreviewImage(a) : undefined}
              />
            ))}
          </div>
        )}
        {message.content !== '' && (
          <UserMessageBubble content={message.content} copied={copied} onCopy={handleCopy} />
        )}
      </div>
    )
  }

  const streaming = message.status === 'streaming'
  // 搜索进行中时搜索块自带转圈，不再叠加跳动的圆点
  const searchPending = message.searches?.some((s) => s.status === 'searching') ?? false
  const waiting = streaming && message.content === '' && !message.reasoning && !searchPending
  // 流式输出中（已有内容但未结束）：在内容下方显示「生成中」胶囊，上游卡住时圆环仍在转
  const trailing = streaming && !waiting && !searchPending
  // 只认有效数字时间戳，避免 null / NaN 落到 1970 或 Invalid Date
  const createdAt = message.createdAt
  const hasCreatedAt = typeof createdAt === 'number' && Number.isFinite(createdAt)

  return (
    <div className="group py-2.5">
      {message.reasoning && <ReasoningBlock message={message} />}
      {message.searches?.map((s) => <SearchBlock key={s.id} search={s} />)}
      {message.content !== '' && <Markdown text={message.content} />}
      {trailing && <StreamingBadge label={t('playground.generating')} />}
      {waiting && <TypingDots label={t('playground.generating')} />}
      {message.status === 'stopped' && (
        <p className="mt-1 text-[11.5px] text-ink-3">{t('playground.stopped')}</p>
      )}
      {message.status === 'error' && (
        <div className="mt-2 flex items-start gap-2 rounded-[10px] bg-danger-soft px-3 py-2.5 text-[12.5px] text-danger">
          <AlertCircle className="mt-px size-4 shrink-0" />
          <span className="min-w-0 break-words">{message.error ?? t('playground.requestFailed')}</span>
        </div>
      )}
      {!streaming && (
        <div className="mt-1.5 flex items-center gap-0.5">
          {message.content !== '' && (
            <ActionButton label={copied ? t('common.copied') : t('common.copy')} onClick={handleCopy}>
              {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
            </ActionButton>
          )}
          {canRegenerate && (
            <ActionButton label={t('playground.regenerate')} onClick={onRegenerate}>
              <RotateCw className="size-3.5" />
            </ActionButton>
          )}
          {(message.model || message.usage || hasCreatedAt) && (
            <span className="ml-2 flex min-w-0 items-center gap-2.5 text-[11px] text-ink-3">
              {hasCreatedAt && (
                <span className="shrink-0 tabular-nums">{formatMonthDayTime(createdAt)}</span>
              )}
              {message.model && <span className="truncate">{message.model}</span>}
              {message.usage && <UsageStats usage={message.usage} reasoning={message.reasoning} />}
            </span>
          )}
        </div>
      )}
    </div>
  )
})

function EmptyState({ hasKey }: { hasKey: boolean }) {
  const { t } = useTranslation()
  return (
    <div className="relative flex h-full min-h-[240px] flex-col items-center justify-center px-4 text-center">
      <div
        aria-hidden="true"
        className="pointer-events-none absolute left-1/2 top-1/2 h-48 w-72 -translate-x-1/2 -translate-y-1/2 rounded-full opacity-25 blur-3xl"
        style={{ background: 'radial-gradient(circle, hsl(var(--primary) / 0.35) 0%, transparent 70%)' }}
      />
      <div className="relative mb-5 grid size-12 place-items-center rounded-[14px] border-[0.5px] border-hairline-2 bg-transparent text-brand shadow-hair">
        <MessageSquarePlus className="size-5" aria-hidden="true" />
      </div>
      <h2 className="relative text-[22px] font-semibold tracking-[-.025em] text-ink">{t('playground.emptyTitle')}</h2>
      <p className="relative mt-2 max-w-md text-[13px] leading-6 text-ink-2">
        {hasKey ? t('playground.emptyHint') : t('playground.noKeyHint')}
      </p>
    </div>
  )
}

interface MessageListProps {
  messages: ChatMessage[]
  isGenerating: boolean
  hasKey: boolean
  onRegenerate: () => void
}

export function MessageList({ messages, isGenerating, hasKey, onRegenerate }: MessageListProps) {
  const { t } = useTranslation()
  const containerRef = useRef<HTMLDivElement>(null)
  const stickRef = useRef(true)
  const prevLengthRef = useRef(messages.length)
  const pageChangedRef = useRef(false)
  const [previewIndex, setPreviewIndex] = useState<number | null>(null)
  // 放大查看覆盖整个会话的全部图片（跨消息、跨分页），按消息与附件顺序排列
  const allImages = messages.flatMap((m) => (m.attachments ?? []).filter((a) => a.kind === 'image'))
  // 用 ref 镜像保持回调引用稳定，避免破坏 MessageItem 的 memo
  const allImagesRef = useRef<Attachment[]>([])
  allImagesRef.current = allImages
  const handlePreviewImage = useCallback((attachment: Attachment) => {
    setPreviewIndex(allImagesRef.current.indexOf(attachment))
  }, [])
  // 用户手动选的页码。默认跟随最后一页；记下选页时的消息数，消息数变化（发送 / 重新生成）后失效，
  // 回到最后一页，与「新消息自动回到底部」的行为一致
  const [picked, setPicked] = useState<{ page: number; length: number } | null>(null)

  const totalPages = Math.max(1, Math.ceil(messages.length / MESSAGES_PER_PAGE))
  const page =
    picked && picked.length === messages.length ? Math.min(Math.max(1, picked.page), totalPages) : totalPages
  const isLastPage = page === totalPages
  const pageMessages = messages.slice((page - 1) * MESSAGES_PER_PAGE, page * MESSAGES_PER_PAGE)

  const updateStick = (el: HTMLDivElement) => {
    stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < STICK_THRESHOLD_PX
  }

  useLayoutEffect(() => {
    const el = containerRef.current
    if (!el) return
    // 手动翻页：从新一页的顶部开始阅读
    if (pageChangedRef.current) {
      pageChangedRef.current = false
      prevLengthRef.current = messages.length
      el.scrollTop = 0
      updateStick(el)
      return
    }
    // 新增消息（用户刚发送 / 重新生成）时无条件回到底部；流式追加只在用户没有上滚时跟随
    if (messages.length > prevLengthRef.current) stickRef.current = true
    prevLengthRef.current = messages.length
    if (isLastPage && stickRef.current) el.scrollTop = el.scrollHeight
  }, [messages, page, isLastPage])

  const handleScroll = () => {
    const el = containerRef.current
    if (el) updateStick(el)
  }

  const handlePage = (next: number) => {
    if (next === page) return
    pageChangedRef.current = true
    setPicked({ page: next, length: messages.length })
  }

  const lastAssistantId = [...messages].reverse().find((m) => m.role === 'assistant')?.id

  return (
    <>
      <div ref={containerRef} onScroll={handleScroll} className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto h-full w-full px-4 py-4 md:w-[95%] md:px-0">
          {messages.length === 0 ? (
            <EmptyState hasKey={hasKey} />
          ) : (
            pageMessages.map((m) => (
              <MessageItem
                key={m.id}
                message={m}
                canRegenerate={!isGenerating && m.id === lastAssistantId}
                onRegenerate={onRegenerate}
                onPreviewImage={handlePreviewImage}
              />
            ))
          )}
        </div>
      </div>
      {totalPages > 1 && (
        <div className="flex shrink-0 items-center justify-center gap-3 border-t-[0.5px] border-hairline px-4 py-1.5">
          <span className="text-[11.5px] tabular-nums text-ink-3">
            {t('common.pageInfoSimple', { current: page, total: totalPages })}
          </span>
          <Pager page={page} totalPages={totalPages} onPage={handlePage} />
        </div>
      )}
      <ImageLightbox
        images={allImages.map((a) => ({ src: imageDataUrl(a), alt: a.name }))}
        index={previewIndex}
        onIndexChange={setPreviewIndex}
        onClose={() => setPreviewIndex(null)}
      />
    </>
  )
}
