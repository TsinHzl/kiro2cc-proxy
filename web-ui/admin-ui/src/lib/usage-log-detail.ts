// Copyright (c) 2026 Harllan He. Licensed under MIT.
import type { ModelPricing, UsageRecord } from '@/types/api'

/** Anthropic 官方 5 分钟缓存写入价为输入单价的 1.25 倍（公开定价表未单列该档） */
const CACHE_WRITE_5M_MULTIPLIER = 1.25

/** 上游未回传 `creditsUsed` 时的降级估算（USD → Kiro credits） */
const USD_TO_CREDITS_RATE = 0.72

export type UsageCostItemKey = 'input' | 'cacheRead' | 'cacheWrite' | 'output'

export interface UsageCostRow {
  key: UsageCostItemKey
  tokens: number
  /** 模型未收录公开定价时为 null */
  cost: number | null
}

export interface UsageCostBreakdown {
  rows: UsageCostRow[]
  /** 无公开定价时为 null */
  totalCost: number | null
}

export function formatCost(cost: number): string {
  return `$${cost.toFixed(4)}`
}

/** 模型着色槽位：opus 归 brand，sonnet 归 ok，haiku 走中性 ink-2，其余弱化 */
export function modelColorClass(model: string): string {
  const lower = model.toLowerCase()
  if (lower.includes('opus')) return 'text-brand'
  if (lower.includes('sonnet')) return 'text-ok'
  if (lower.includes('haiku')) return 'text-ink-2'
  return 'text-ink-3'
}

/** 详情金额格式：保留 6 位小数（分项金额常小于 0.01） */
export function formatUsdFine(value: number): string {
  return `$${value.toFixed(6)}`
}

export function fallbackCredits(cost: number): number {
  return cost / USD_TO_CREDITS_RATE
}

/**
 * 模型档位换算率，逐字镜像后端 `src/model/usage.rs::get_k_ref`（各档为实测值）。
 * 判定顺序即优先级：新 opus → 旧 opus → 未知 opus/fable 兜底 → sonnet/haiku 默认。
 * 仅经 `recordCredits` 对外生效 —— 消费方一律走 `recordCredits(record)`，不直接取档位。
 */
function getKRef(model: string): number {
  const m = model.toLowerCase()
  if (
    m.includes('opus-4-7') ||
    m.includes('opus-4.7') ||
    m.includes('opus-4-8') ||
    m.includes('opus-4.8') ||
    m.includes('opus-5') ||
    m.includes('opus.5')
  ) {
    return 2.36
  }
  if (m.includes('opus-4-5') || m.includes('opus-4.5') || m.includes('opus-4-6') || m.includes('opus-4.6')) {
    return 1.9
  }
  if (m.includes('opus') || m.includes('fable')) {
    return 2.36
  }
  return 1.43
}

/** 单条记录的积分：优先真实值，缺失时按该记录模型的档位估算 */
export function recordCredits(record: UsageRecord): number {
  return record.creditsUsed ?? record.estimatedCost * getKRef(record.model)
}

/**
 * 缓存命中率 = 缓存读取 / 输入总计。
 *
 * 分母取 `inputTokens`（输入总计，本身已含缓存读取），与同一单元格第三、四行
 * 展示的「缓存读取」和「输入总计」同源，保证三个数字互相自洽。旧记录可能缺
 * `cacheReadInputTokens`（按 0 计）；`inputTokens` 为 0 时无意义，返回 null 不渲染。
 */
export function cacheHitRate(record: UsageRecord): number | null {
  const total = record.inputTokens
  if (!total || total <= 0) return null
  const read = record.cacheReadInputTokens ?? 0
  return Math.min(100, Math.max(0, (read / total) * 100))
}

/** 毫秒 → 「X.Xs」展示（≥60s 转分秒「Xm XXs」，先取整总秒数避免 60s 进位残留） */
export function formatDurationMs(ms: number): string {
  const total = Math.round(ms / 1000)
  if (total >= 60) {
    return `${Math.floor(total / 60)}m ${String(total % 60).padStart(2, '0')}s`
  }
  return `${(ms / 1000).toFixed(1)}s`
}

function nonNegative(n: number | undefined): number {
  return n != null && Number.isFinite(n) && n > 0 ? n : 0
}

/**
 * 按模型公开定价（美元 / 百万 tokens）拆分费用明细。
 *
 * `inputTokens` 为含缓存的总输入：普通输入 = 总输入 − 缓存读取 − 缓存写入；
 * 缓存写入按 Anthropic 5 分钟档 1.25 × 输入单价估算（公开定价表未单列该档）。
 * 无公开定价时 `cost` / `totalCost` 为 null，但用量仍照常返回。
 */
export function buildUsageCostBreakdown(
  record: Pick<
    UsageRecord,
    'inputTokens' | 'outputTokens' | 'cacheReadInputTokens' | 'cacheCreationInputTokens'
  >,
  pricing: ModelPricing | null | undefined,
): UsageCostBreakdown {
  const inputTotal = nonNegative(record.inputTokens)
  const cacheRead = Math.min(nonNegative(record.cacheReadInputTokens), inputTotal)
  const cacheWrite = Math.min(
    nonNegative(record.cacheCreationInputTokens),
    Math.max(0, inputTotal - cacheRead),
  )
  const uncachedInput = Math.max(0, inputTotal - cacheRead - cacheWrite)
  const output = nonNegative(record.outputTokens)

  const rates =
    pricing &&
    [pricing.input, pricing.cacheRead, pricing.output].every((v) => Number.isFinite(v) && v >= 0)
      ? pricing
      : null
  const perMillion = (tokens: number, rate: number) => (tokens / 1_000_000) * rate

  const rows: UsageCostRow[] = [
    { key: 'input', tokens: uncachedInput, cost: rates ? perMillion(uncachedInput, rates.input) : null },
    { key: 'cacheRead', tokens: cacheRead, cost: rates ? perMillion(cacheRead, rates.cacheRead) : null },
    {
      key: 'cacheWrite',
      tokens: cacheWrite,
      cost: rates ? perMillion(cacheWrite, rates.input * CACHE_WRITE_5M_MULTIPLIER) : null,
    },
    { key: 'output', tokens: output, cost: rates ? perMillion(output, rates.output) : null },
  ]
  const totalCost = rates ? rows.reduce((sum, row) => sum + (row.cost ?? 0), 0) : null
  return { rows, totalCost }
}

/** 详情弹窗时间格式：中文「2026年12月19日 15:19:33」，英文「December 19, 2026 at 15:19:33」 */
export function formatUsageDetailDate(iso: string, locale: string): string {
  const date = new Date(iso)
  if (Number.isNaN(date.getTime())) return '—'
  return new Intl.DateTimeFormat(locale, {
    year: 'numeric',
    month: 'long',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  }).format(date)
}

/** 输出速度（tok/s）：优先取首字之后的有效生成时长；无首字或时长不足时返回 null */
export function outputSpeedTokPerSec(
  outputTokens: number,
  durationMs: number | undefined,
  firstTokenMs: number | undefined,
): number | null {
  if (!(outputTokens > 0) || durationMs == null || !Number.isFinite(durationMs) || !(durationMs > 0)) {
    return null
  }
  const generationMs =
    firstTokenMs != null && firstTokenMs > 0 && durationMs > firstTokenMs
      ? durationMs - firstTokenMs
      : durationMs
  if (!(generationMs > 0)) return null
  const speed = outputTokens / (generationMs / 1000)
  return Number.isFinite(speed) ? speed : null
}

/** 从 User-Agent 提取客户端短名（仅用于详情展示） */
export function clientNameFromUserAgent(ua: string | undefined): string | null {
  if (!ua) return null
  const lower = ua.toLowerCase()
  if (lower.startsWith('claude-cli') || lower.startsWith('claude-code')) return 'Claude Code'
  if (lower.includes('codex')) return 'Codex CLI'
  if (lower.includes('opencode')) return 'OpenCode'
  const token = ua.trim().split(/\s+/)[0]?.split('/')[0]
  return token ? token : null
}
