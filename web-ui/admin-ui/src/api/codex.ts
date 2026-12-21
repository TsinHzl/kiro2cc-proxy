// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { api } from '@/api/credentials'
import { saveBlob } from '@/lib/download'
import { exceedsImportLimit } from '@/lib/codex-files'
import type { SuccessResponse } from '@/types/api'
import type {
  CodexAccount,
  CodexAccountModels,
  CodexAccountsResponse,
  CodexImportKind,
  CodexImportResult,
  CodexLoginSession,
  CodexStats,
  CodexTestResult,
  OfficialHistory,
  ResetCreditsDetail,
  ResetCreditsOutcome,
} from '@/types/codex'

export async function getOfficialHistory(id: number, days: number) {
  const { data } = await api.get<OfficialHistory>(`/codex/accounts/${id}/official-usage`, { params: { days } })
  return data
}

export async function getCodexStats(id: number, days: number) {
  const { data } = await api.get<CodexStats>(`/codex/accounts/${id}/usage/stats`, { params: { days } })
  return data
}

export async function getCodexEnabled(): Promise<{ enabled: boolean }> {
  const { data } = await api.get<{ enabled: boolean }>('/config/codex-enabled')
  return data
}

export async function setCodexEnabled(enabled: boolean): Promise<SuccessResponse> {
  const { data } = await api.put<SuccessResponse>('/config/codex-enabled', { enabled })
  return data
}

export async function getCodexAccountModels(keyId?: number): Promise<CodexAccountModels> {
  const { data } = await api.get<CodexAccountModels>('/codex/account-models', {
    params: keyId == null ? undefined : { api_key_id: keyId },
  })
  return data
}

/** 查询指定账号支持且可路由的模型（测试连接弹窗用） */
export async function getCodexAccountSupportedModels(id: number): Promise<CodexAccountModels> {
  const { data } = await api.get<CodexAccountModels>(`/codex/accounts/${id}/models`)
  return data
}

export async function getCodexAccounts(): Promise<CodexAccountsResponse> {
  const { data } = await api.get<CodexAccountsResponse>('/codex/accounts')
  return data
}

export async function exportCodexAccounts(ids: number[], healthy: boolean, format: 'json' | 'txt') {
  const { data, headers } = await api.post<Blob>(
    '/codex/accounts/export',
    { ids, healthy, format },
    { responseType: 'blob' },
  )
  const count = Number(headers['x-export-count'])
  if (!Number.isInteger(count) || count < 0 || count > ids.length) {
    throw new Error('Invalid export count')
  }
  if (count > 0) {
    saveBlob(data, `codex-${Date.now()}-${count}.${format}`)
  }
  return { count, oversized: exceedsImportLimit(count, data.size) }
}

export async function importCodexAccounts(
  kind: CodexImportKind,
  tokens: string[],
): Promise<CodexImportResult[]> {
  const { data } = await api.post<{ results: CodexImportResult[] }>('/codex/accounts/import', { kind, tokens })
  return data.results
}

export async function startCodexLogin(): Promise<CodexLoginSession> {
  const { data } = await api.post<CodexLoginSession>('/codex/oauth/auth-url', {})
  return data
}

export async function finishCodexLogin(sessionId: string, callbackUrl: string): Promise<SuccessResponse> {
  const { data } = await api.post<SuccessResponse>('/codex/oauth/exchange', { sessionId, callbackUrl })
  return data
}

export async function deleteCodexAccount(id: number): Promise<SuccessResponse> {
  const { data } = await api.delete<SuccessResponse>(`/codex/accounts/${id}`)
  return data
}

export async function setCodexAccountDisabled(id: number, disabled: boolean): Promise<SuccessResponse> {
  const { data } = await api.post<SuccessResponse>(`/codex/accounts/${id}/disabled`, { disabled })
  return data
}

export async function resetCodexAccount(id: number): Promise<SuccessResponse> {
  const { data } = await api.post<SuccessResponse>(`/codex/accounts/${id}/reset`, {})
  return data
}

/** 刷新令牌并拉取最新额度 */
export async function refreshCodexAccount(id: number): Promise<CodexAccount> {
  const { data } = await api.post<CodexAccount>(`/codex/accounts/${id}/refresh`, {})
  return data
}

/** 只拉取额度 */
export async function refreshCodexUsage(id: number): Promise<CodexAccount> {
  const { data } = await api.post<CodexAccount>(`/codex/accounts/${id}/usage`, {})
  return data
}

export async function testCodexAccount(
  id: number,
  model?: string,
  signal?: AbortSignal,
): Promise<CodexTestResult> {
  const { data } = await api.post<CodexTestResult>(`/codex/accounts/${id}/test`, { model }, { signal })
  return data
}

export async function getCodexResetCredits(id: number): Promise<ResetCreditsDetail> {
  const { data } = await api.get<ResetCreditsDetail>(`/codex/accounts/${id}/reset-credits`)
  return data
}

export async function resetCodexCredits(id: number): Promise<ResetCreditsOutcome> {
  const { data } = await api.post<ResetCreditsOutcome>(`/codex/accounts/${id}/reset-credits`, {})
  return data
}
