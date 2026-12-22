// Copyright (c) 2026 Harllan He. Licensed under MIT.
// Codex 账号管理接口类型（对应 /api/admin/codex/*）

import type { ModelItem } from '@/types/api'

export interface OfficialClientSplit {
  credits: number
  turns: number
}

export interface OfficialDay {
  date: string
  credits: number
  tokens: number | null
  turns: number | null
  settled: boolean
  clients: Record<string, OfficialClientSplit>
  models: Record<string, number>
  modelTurns: Record<string, number>
}

export interface OfficialHistory {
  rows: OfficialDay[]
  start: string
  end: string
  creditsPerUsd: number
}

export interface CodexTotals {
  requests: number
  inputTokens: number
  outputTokens: number
  cacheReadTokens: number
  reasoningTokens: number
  cost: number
}

export interface CodexStats {
  fromDate: string
  toDate: string
  total: CodexTotals
  history: Record<string, CodexTotals>
  models: Array<CodexTotals & { model: string }>
  byApiKey: Array<CodexTotals & { apiKeyId: number; name: string | null; masked: string | null }>
  retried: number
  quality: {
    completedRequests: number
    avgDurationMs: number
    durationSamples: number
    avgFirstTokenMs: number
    firstTokenSamples: number
    p95DurationMs: number
    streamRate: number
    streamRequests: number
  }
}

export interface CodexAccountModels {
  data: ModelItem[]
  succeeded: number
  failed: number
}

export type CodexStatus = 'active' | 'rate_limited' | 'unauthorized' | 'error' | 'disabled'

export interface CodexUsage {
  percent5h: number | null
  reset5hAt: string | null
  percent7d: number | null
  reset7dAt: string | null
  updatedAt: string | null
  /** 剩余「主动重置次数」 */
  rateLimitResetCredits?: number | null
  /** 当下「可应用」的重置次数（未触限时为 0） */
  applicableResetCredits?: number | null
}

export interface CodexAccount {
  id: number
  email: string
  planType: string
  chatgptAccountId: string
  status: CodexStatus
  errorMessage: string | null
  /** 只有 access_token、无法续期 */
  atOnly: boolean
  disabled: boolean
  cooldownUntil: string | null
  usage: CodexUsage
  /** 今日 7d 已用百分比相对昨日最新的增量；重置或缺少昨日记录时为今日最新，无数据为 null */
  todayPercent7d: number | null
  /** 剩余「主动重置次数」 */
  rateLimitResetCredits?: number | null
  /** 当下「可应用」的重置次数（未触限时为 0） */
  applicableResetCredits?: number | null
  todayRequests: number
  todayTokens: number
  successRequests: number
  errorRequests: number
  rateLimitHits: number
  inputTokens: number
  outputTokens: number
  lastUsedAt: string | null
  lastRefreshAt: string | null
  expiresAt: string | null
  /** 订阅到期/续费时间 */
  subscriptionExpiresAt?: string | null
  createdAt: string
}

export interface CodexAccountsResponse {
  accounts: CodexAccount[]
  total: number
}

export interface CodexImportResult {
  ok: boolean
  email: string | null
  error: string | null
}

export type CodexImportKind = 'refresh_token' | 'access_token'

export interface CodexLoginSession {
  sessionId: string
  authUrl: string
}

export interface CodexTestResult {
  success: boolean
  message: string
  latencyMs: number
  model: string
}

/** 单张「主动重置次数」券的有效期明细 */
export interface ResetCreditItem {
  id: string
  grantedAt: string
  expiresAt: string
}

export interface ResetCreditsDetail {
  availableCount: number
  applicableCount: number
  credits: ResetCreditItem[]
}

export interface ResetCreditsOutcome {
  message: string
  rateLimitResetCredits?: number | null
  windowsReset: number
  usageRefreshed: boolean
}
