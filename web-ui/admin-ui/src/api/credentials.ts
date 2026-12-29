// Copyright (c) 2026 Harllan He. Licensed under MIT.
import axios from 'axios'
import i18n from '@/i18n'
import { storage } from '@/lib/storage'
import {
  createUnauthorizedController,
  retryAfterSeconds,
  runAdminPasswordUpdate,
} from '@/lib/admin-auth'
import { downloadFile } from '@/lib/download'
import { toast } from '@/lib/toast'
import {
  parseTestConnectionBlock,
  type TestConnectionEvent,
} from '@/lib/test-connection'
import type {
  CredentialsStatusResponse,
  BalanceResponse,
  SuccessResponse,
  SetDisabledRequest,
  SetPriorityRequest,
  AddCredentialRequest,
  AddCredentialResponse,
  StartKiroSocialLoginResponse,
  FinishKiroSocialLoginRequest,
  StartKiroDeviceLoginRequest,
  StartKiroDeviceLoginResponse,
  KiroDevicePollRequest,
  KiroDevicePollResponse,
  UpdateCredentialRequest,
  ApiKeyItem,
  CreateApiKeyRequest,
  UpdateApiKeyRequest,
  UsageSummary,
  RpmSnapshot,
  UsageRecordsResponse,
  UsageLogFilter,
  ModelUsage,
  DailySummary,
  CredentialDaySummary,
  CredentialRangeSummary,
  CredentialUsageStats,
  CredentialUsageSummary,
  ThrottleLogsResponse,
  FailureLogsResponse,
  ModelsResponse,
  ChatSession,
  ChatSessionMeta,
  ChatSessionSearchHit,
  ReleaseNotesResponse,
  DumpFilesResponse,
  DumpClearResponse,
  UiPreferences,
  UpdateUiPreferencesRequest,
} from '@/types/api'

// 创建 axios 实例
export const api = axios.create({
  baseURL: '/api/admin',
  headers: {
    'Content-Type': 'application/json',
  },
})

const unauthorizedController = createUnauthorizedController(storage)

export function registerUnauthorizedHandler(handler: (() => void) | null): void {
  unauthorizedController.register(handler)
}

export function registerRateLimitedHandler(handler: ((seconds: number | null) => void) | null): void {
  unauthorizedController.registerRateLimited(handler)
}

export function resetUnauthorizedNotice(): void {
  unauthorizedController.reset()
}

/** 管理员密码校验超时（ms）：避免后端挂起时启动期长期白屏或登录表单卡死 */
const VERIFY_PASSWORD_TIMEOUT_MS = 10_000

/**
 * 使用轻量级受保护端点校验管理员密码（绕过 api 实例拦截器，避免登录校验本身触发全局退登）
 */
export async function verifyAdminPassword(apiKey: string, signal?: AbortSignal): Promise<void> {
  await axios.get('/api/admin/server-info', {
    headers: {
      'Content-Type': 'application/json',
      'x-api-key': apiKey,
    },
    timeout: VERIFY_PASSWORD_TIMEOUT_MS,
    signal,
  })
}

// 请求拦截器添加 API Key
api.interceptors.request.use((config) => {
  const apiKey = storage.getApiKey()
  if (apiKey) {
    config.headers['x-api-key'] = apiKey
  }
  return config
})

// 响应拦截器：401 清理失效的本地密码并通知回到登录页；429（管理密码连续输错锁定）
// 保留本地密码但同样回到登录页展示锁定倒计时，避免面板内所有请求静默失败
api.interceptors.response.use(
  (response) => response,
  (error) => {
    if (!unauthorizedController.handleError(error)) {
      if (unauthorizedController.handleRateLimited(error)) {
        toast.error(
          i18n.t('login.tooManyAttempts', {
            seconds: retryAfterSeconds(error) ?? 60,
          })
        )
      }
    }
    return Promise.reject(error)
  }
)

function accountFilter(id: number | null | undefined) {
  if (id == null) return {}
  return { [id < 0 ? 'codex_account_id' : 'credential_id']: Math.abs(id) }
}

function sourceFilter(source: UsageLogFilter['source']) {
  return source ? { source } : {}
}

// 获取所有凭据状态
export async function getCredentials(): Promise<CredentialsStatusResponse> {
  const { data } = await api.get<CredentialsStatusResponse>('/credentials')
  return data
}

// 设置凭据禁用状态
export async function setCredentialDisabled(
  id: number,
  disabled: boolean
): Promise<SuccessResponse> {
  const { data } = await api.post<SuccessResponse>(
    `/credentials/${id}/disabled`,
    { disabled } as SetDisabledRequest
  )
  return data
}

/** 批量启停：204 表示账号已处于目标状态，未写入。 */
export async function setBatchCredentialDisabled(id: number, disabled: boolean): Promise<boolean> {
  const payload: SetDisabledRequest = { disabled, onlyIfChanged: true }
  const response = await api.post(`/credentials/${id}/disabled`, payload)
  return response.status !== 204
}

// 设置凭据优先级
export async function setCredentialPriority(
  id: number,
  priority: number
): Promise<SuccessResponse> {
  const { data } = await api.post<SuccessResponse>(
    `/credentials/${id}/priority`,
    { priority } as SetPriorityRequest
  )
  return data
}

// 重置失败计数
export async function resetCredentialFailure(
  id: number
): Promise<SuccessResponse> {
  const { data } = await api.post<SuccessResponse>(`/credentials/${id}/reset`)
  return data
}

// 获取凭据余额
export async function getCredentialBalance(id: number): Promise<BalanceResponse> {
  const { data } = await api.get<BalanceResponse>(`/credentials/${id}/balance`)
  return data
}

// 添加新凭据
export async function addCredential(
  req: AddCredentialRequest
): Promise<AddCredentialResponse> {
  const { data } = await api.post<AddCredentialResponse>('/credentials', req)
  return data
}

// 删除凭据
export async function deleteCredential(id: number): Promise<SuccessResponse> {
  const { data } = await api.delete<SuccessResponse>(`/credentials/${id}`)
  return data
}

// 更新凭据
export async function updateCredential(id: number, req: UpdateCredentialRequest): Promise<SuccessResponse> {
  const { data } = await api.put<SuccessResponse>(`/credentials/${id}`, req)
  return data
}

// 获取负载均衡模式
export async function getLoadBalancingMode(): Promise<{ mode: 'priority' | 'balanced' }> {
  const { data } = await api.get<{ mode: 'priority' | 'balanced' }>('/config/load-balancing')
  return data
}

// 设置负载均衡模式
export async function setLoadBalancingMode(mode: 'priority' | 'balanced'): Promise<{ mode: 'priority' | 'balanced' }> {
  const { data } = await api.put<{ mode: 'priority' | 'balanced' }>('/config/load-balancing', { mode })
  return data
}

// 获取 Suggestion Mode 放行开关
export async function getSuggestionMode(): Promise<{ enabled: boolean }> {
  const { data } = await api.get<{ enabled: boolean }>('/config/suggestion-mode')
  return data
}

// 设置 Suggestion Mode 放行开关
export async function setSuggestionMode(enabled: boolean): Promise<{ success: boolean; message: string }> {
  const { data } = await api.put<{ success: boolean; message: string }>('/config/suggestion-mode', { enabled })
  return data
}

// 获取运行时配置（port / proxyUrl / writeChunkingMaxLines）
export async function getRuntimeConfig(): Promise<{
  port: number
  proxyUrl: string | null
  writeChunkingMaxLines: number
}> {
  const { data } = await api.get<{
    port: number
    proxyUrl: string | null
    writeChunkingMaxLines: number
  }>('/config/runtime')
  return data
}

// 设置运行时配置（仅更新传入字段；writeChunkingMaxLines 热生效，port/proxyUrl 重启后生效）
export async function setRuntimeConfig(payload: {
  writeChunkingMaxLines?: number
  port?: number
  proxyUrl?: string
}): Promise<{ success: boolean; message: string }> {
  const { data } = await api.put<{ success: boolean; message: string }>('/config/runtime', payload)
  return data
}

// 沿用原管理接口地址。
export async function getClientTokenPassthrough(): Promise<{ scale: number }> {
  const { data } = await api.get<{ scale: number }>('/config/client-token-passthrough')
  return data
}

// 设置客户端 Token 上报比例。
export async function setClientTokenPassthrough(scale: number): Promise<{ success: boolean; message: string }> {
  const { data } = await api.put<{ success: boolean; message: string }>('/config/client-token-passthrough', { scale })
  return data
}

// 获取思考文本化开关
export async function getThinkingAsText(): Promise<{ enabled: boolean }> {
  const { data } = await api.get<{ enabled: boolean }>('/config/thinking-as-text')
  return data
}

// 设置思考文本化开关
export async function setThinkingAsText(enabled: boolean): Promise<{ success: boolean; message: string }> {
  const { data } = await api.put<{ success: boolean; message: string }>('/config/thinking-as-text', { enabled })
  return data
}

// 获取思考折叠开关
export async function getThinkingCollapse(): Promise<{ enabled: boolean }> {
  const { data } = await api.get<{ enabled: boolean }>('/config/thinking-collapse')
  return data
}

// 设置思考折叠开关
export async function setThinkingCollapse(enabled: boolean): Promise<{ success: boolean; message: string }> {
  const { data } = await api.put<{ success: boolean; message: string }>('/config/thinking-collapse', { enabled })
  return data
}

// 获取会话 credits 汇总行开关
export async function getShowSessionCredits(): Promise<{ enabled: boolean }> {
  const { data } = await api.get<{ enabled: boolean }>('/config/show-session-credits')
  return data
}

// 设置会话 credits 汇总行开关
export async function setShowSessionCredits(enabled: boolean): Promise<{ success: boolean; message: string }> {
  const { data } = await api.put<{ success: boolean; message: string }>('/config/show-session-credits', { enabled })
  return data
}

// 获取/设置隐私脱敏开关（secrets 密钥类 / personal 个人信息类）
export async function getRedact(kind: 'secrets' | 'personal'): Promise<{ enabled: boolean }> {
  const { data } = await api.get<{ enabled: boolean }>(`/config/redact-${kind}`)
  return data
}

export async function setRedact(
  kind: 'secrets' | 'personal',
  enabled: boolean,
): Promise<{ success: boolean; message: string }> {
  const { data } = await api.put<{ success: boolean; message: string }>(`/config/redact-${kind}`, { enabled })
  return data
}

// 获取全局 kiro-cli 请求形态开关
export async function getCliProtocol(): Promise<{ enabled: boolean }> {
  const { data } = await api.get<{ enabled: boolean }>('/config/cli-protocol')
  return data
}

// 设置全局 kiro-cli 请求形态开关
export async function setCliProtocol(enabled: boolean): Promise<{ success: boolean; message: string }> {
  const { data } = await api.put<{ success: boolean; message: string }>('/config/cli-protocol', { enabled })
  return data
}

// 获取 Kiro 请求体落盘取证开关
export async function getDumpKiroBody(): Promise<{ enabled: boolean }> {
  const { data } = await api.get<{ enabled: boolean }>('/config/dump-kiro-body')
  return data
}

// 设置 Kiro 请求体落盘取证开关
export async function setDumpKiroBody(enabled: boolean): Promise<{ success: boolean; message: string }> {
  const { data } = await api.put<{ success: boolean; message: string }>('/config/dump-kiro-body', { enabled })
  return data
}

// 获取 DEBUG 日志开关
export async function getDebugLogs(): Promise<{ enabled: boolean }> {
  const { data } = await api.get<{ enabled: boolean }>('/config/debug-logs')
  return data
}

// 设置 DEBUG 日志开关（全局热生效：控制台 / 日志文件 / 日志页三处一致）
export async function setDebugLogs(enabled: boolean): Promise<{ success: boolean; message: string }> {
  const { data } = await api.put<{ success: boolean; message: string }>('/config/debug-logs', { enabled })
  return data
}

// 获取 dump 落盘文件清单（仅 JSON；二进制下载走 fetch + Blob，不经本层）
export async function getDumpFiles(): Promise<DumpFilesResponse> {
  const { data } = await api.get<DumpFilesResponse>('/dump-kiro-body/files')
  return data
}

// 清空全部 dump 落盘文件
export async function clearDumpFiles(): Promise<DumpClearResponse> {
  const { data } = await api.delete<DumpClearResponse>('/dump-kiro-body/files')
  return data
}

// ============ 服务器信息 ============

// 获取服务器信息
export async function getServerInfo(): Promise<{ version: string }> {
  const { data } = await api.get<{ version: string }>('/server-info')
  return data
}

// ============ API Key 管理 ============

export type SystemPrompt = { name: string; text: string }
export type PromptLibrary = {
  presets: Record<string, SystemPrompt>
  bindings: Record<number, string>
}

type PromptChange =
  | ({ action: 'create' } & SystemPrompt)
  | ({ action: 'edit'; id: string } & SystemPrompt)
  | { action: 'delete'; id: string }
  | { action: 'bind'; keyId: number; presetId: string | null }

export async function getSystemPrompts() {
  const { data } = await api.get<PromptLibrary>('/system-prompt-presets')
  return data
}

export async function updateSystemPrompts(change: PromptChange) {
  const { data } = await api.post<PromptLibrary>('/system-prompt-presets', change)
  return data
}

// 获取所有 API Key
export async function getApiKeys(): Promise<ApiKeyItem[]> {
  const { data } = await api.get<ApiKeyItem[]>('/api-keys')
  return data
}

// 创建 API Key
export async function createApiKey(req: CreateApiKeyRequest): Promise<ApiKeyItem> {
  const { data } = await api.post<ApiKeyItem>('/api-keys', req)
  return data
}

// 更新 API Key
export async function updateApiKey(id: number, req: UpdateApiKeyRequest): Promise<ApiKeyItem> {
  const { data } = await api.put<ApiKeyItem>(`/api-keys/${id}`, req)
  return data
}

// 删除 API Key
export async function deleteApiKey(id: number): Promise<SuccessResponse> {
  const { data } = await api.delete<SuccessResponse>(`/api-keys/${id}`)
  return data
}

// ============ API Key 用量 ============

// 获取所有 API Key 用量概览
export async function getAllUsage(): Promise<UsageSummary[]> {
  const { data } = await api.get<UsageSummary[]>('/api-keys/usage')
  return data
}

// 重置单个 API Key 用量
export async function resetKeyUsage(id: number): Promise<SuccessResponse> {
  const { data } = await api.delete<SuccessResponse>(`/api-keys/${id}/usage`)
  return data
}

// 分页获取单个 API Key 的原始请求记录
export async function getKeyUsageRecords(
  id: number,
  page: number,
  pageSize: number
): Promise<UsageRecordsResponse> {
  const { data } = await api.get<UsageRecordsResponse>(
    `/api-keys/${id}/usage/records`,
    { params: { page, page_size: pageSize } }
  )
  return data
}

export async function getCredentialUsageRecords(
  id: number,
  page: number,
  pageSize: number,
  model?: string | null,
): Promise<UsageRecordsResponse> {
  const params: Record<string, string | number> = { page, page_size: pageSize }
  if (model) params.model = model
  const { data } = await api.get<UsageRecordsResponse>(
    `/credentials/${id}/usage/records`,
    { params }
  )
  return data
}

// ============ 使用日志 CSV 下载 ============

// 下载 CST 闭区间 [from, to] 内请求记录（from/to 为 YYYY-MM-DD，可选按 API Key / 账号过滤）
export function downloadUsageRecordsCsv(
  from: string,
  to: string,
  filter?: UsageLogFilter,
): Promise<void> {
  const params: Record<string, string> = { from, to }
  if (filter?.apiKeyId != null) params.api_key_id = String(filter.apiKeyId)
  if (filter?.model) params.model = filter.model
  if (filter?.ip) params.ip = filter.ip
  for (const [key, id] of Object.entries(accountFilter(filter?.credentialId))) params[key] = String(id)
  Object.assign(params, sourceFilter(filter?.source))
  return downloadFile('/api/admin/usage/records/download', params, `usage-logs-${from}_${to}.csv`)
}

// 下载单个账号全部留存的请求记录（可选按模型过滤）
export function downloadCredentialUsageRecordsCsv(id: number, model?: string | null): Promise<void> {
  const params = model ? { model } : undefined
  return downloadFile(`/api/admin/credentials/${id}/usage/records/download`, params, `usage-logs-credential-${id}.csv`)
}

// 下载单个 API Key 全部留存的请求记录
export function downloadKeyUsageRecordsCsv(id: number): Promise<void> {
  return downloadFile(`/api/admin/api-keys/${id}/usage/records/download`, undefined, `usage-logs-key-${id}.csv`)
}

// 导出账号为 KAM JSON（ids 为空时导出全部）
export function exportCredentials(ids?: number[]): Promise<void> {
  return downloadFile(
    '/api/admin/credentials/export',
    ids && ids.length > 0 ? { ids: ids.join(',') } : undefined,
    'kiro-account-manager-export.json'
  )
}

// 获取单账号全部留存记录的用量汇总（不限日期，可选按模型过滤）
export async function getCredentialUsageSummary(
  id: number,
  model?: string | null,
): Promise<CredentialUsageSummary> {
  const { data } = await api.get<CredentialUsageSummary>(
    `/credentials/${id}/usage/summary`,
    { params: model ? { model } : undefined }
  )
  return data
}

// 获取单账号 CST 今日的用量汇总（可选按模型过滤）
export async function getCredentialTodaySummary(
  id: number,
  model?: string | null,
): Promise<CredentialDaySummary> {
  const { data } = await api.get<CredentialDaySummary>(
    `/credentials/${id}/usage/today`,
    { params: model ? { model } : undefined }
  )
  return data
}

// 获取单账号 CST 最近 N 天（含今日）的用量汇总（7days / 30days）
export async function getCredentialRangeSummary(
  id: number,
  range: '7days' | '30days'
): Promise<CredentialRangeSummary> {
  const { data } = await api.get<CredentialRangeSummary>(
    `/credentials/${id}/usage/${range}`
  )
  return data
}

// 获取单账号用量详情统计（days：0 表示全部）
export async function getCredentialUsageStats(
  id: number,
  days: number
): Promise<CredentialUsageStats> {
  const { data } = await api.get<CredentialUsageStats>(
    `/credentials/${id}/usage/stats`,
    { params: { days } }
  )
  return data
}

// ============ RPM 监控 ============

// 获取实时 RPM 数据
export async function getRpm(): Promise<RpmSnapshot> {
  const { data } = await api.get<RpmSnapshot>('/rpm')
  return data
}

// ============ 认证密钥管理 ============

export async function getAuthKeys(): Promise<{ adminPsw: string }> {
  const { data } = await api.get<{ adminPsw: string }>('/config/auth-keys')
  return data
}

export async function setAuthKeys(payload: { adminPsw?: string }): Promise<{ success: boolean; message: string }> {
  return runAdminPasswordUpdate(storage, unauthorizedController, payload.adminPsw, async () => {
    const { data } = await api.put<{ success: boolean; message: string }>('/config/auth-keys', payload)
    return data
  })
}

// ============ 支持的模型 ============

export async function getModels(): Promise<ModelsResponse> {
  const { data } = await api.get<ModelsResponse>('/models')
  return data
}

// 获取指定账号支持的模型
export async function getCredentialModels(id: number): Promise<ModelsResponse> {
  const { data } = await api.get<ModelsResponse>(`/credentials/${id}/models`)
  return data
}

// ============ 测试连接 ============

/**
 * 测试连接：只发往指定账号，流式返回增量文本与统计。
 *
 * EventSource 不支持自定义请求头，故与 playground/stream.ts 一样用 fetch + ReadableStream 解析 SSE。
 */
export async function streamCredentialTest(
  id: number,
  model: string,
  handlers: { onEvent: (event: TestConnectionEvent) => void; signal?: AbortSignal }
): Promise<void> {
  const res = await fetch(
    `/api/admin/credentials/${id}/test-connection?model=${encodeURIComponent(model)}`,
    {
      headers: {
        'x-api-key': storage.getApiKey() ?? '',
        Accept: 'text/event-stream',
      },
      signal: handlers.signal,
    }
  )
  if (!res.ok) throw new Error(`HTTP ${res.status}`)
  if (!res.body) throw new Error('Empty response body')

  const reader = res.body.getReader()
  const decoder = new TextDecoder()
  let buffer = ''
  // 后端所有收尾路径都会发 done 或 error；没收到说明流被中途截断
  let ended = false
  const dispatch = (event: TestConnectionEvent | null) => {
    if (!event) return
    if (event.event === 'done' || event.event === 'error') ended = true
    handlers.onEvent(event)
  }
  for (;;) {
    const { done, value } = await reader.read()
    // 对拼接后的整段缓冲做换行归一化，避免 "\r" 与 "\n" 被切到两个 chunk 时漏替换
    buffer = (buffer + decoder.decode(value, { stream: !done })).replace(/\r\n/g, '\n')
    let sep = buffer.indexOf('\n\n')
    while (sep !== -1) {
      dispatch(parseTestConnectionBlock(buffer.slice(0, sep)))
      buffer = buffer.slice(sep + 2)
      sep = buffer.indexOf('\n\n')
    }
    if (done) break
  }
  if (buffer.trim() !== '') dispatch(parseTestConnectionBlock(buffer))
  if (!ended && !handlers.signal?.aborted) throw new Error('SSE: unexpected EOF')
}

// ============ 对话会话 ============

export async function getChatSessions(): Promise<ChatSessionMeta[]> {
  const { data } = await api.get<ChatSessionMeta[]>('/chat/sessions')
  return data
}

/** 搜索会话：标题 + 消息正文，大小写不敏感；空关键词返回空数组 */
export async function searchChatSessions(
  query: string,
  signal?: AbortSignal
): Promise<ChatSessionSearchHit[]> {
  const { data } = await api.get<ChatSessionSearchHit[]>('/chat/sessions/search', {
    params: { q: query },
    signal,
  })
  return data
}

export async function getChatSession<M>(id: string): Promise<ChatSession<M>> {
  const { data } = await api.get<ChatSession<M>>(`/chat/sessions/${id}`)
  return data
}

export async function createChatSession(title: string, messages: unknown[]): Promise<ChatSessionMeta> {
  const { data } = await api.post<ChatSessionMeta>('/chat/sessions', { title, messages })
  return data
}

export async function updateChatSession(
  id: string,
  messages: unknown[],
  title?: string
): Promise<ChatSessionMeta> {
  const { data } = await api.put<ChatSessionMeta>(`/chat/sessions/${id}`, { title, messages })
  return data
}

export async function renameChatSession(
  id: string,
  title: string
): Promise<ChatSessionMeta> {
  const { data } = await api.put<ChatSessionMeta>(`/chat/sessions/${id}`, { title })
  return data
}

export async function setChatSessionPinned(
  id: string,
  pinned: boolean
): Promise<ChatSessionMeta> {
  const { data } = await api.put<ChatSessionMeta>(`/chat/sessions/${id}`, { pinned })
  return data
}

export async function deleteChatSession(id: string): Promise<SuccessResponse> {
  const { data } = await api.delete<SuccessResponse>(`/chat/sessions/${id}`)
  return data
}

export async function clearChatSessions(): Promise<{ success: boolean; removed: number }> {
  const { data } = await api.delete<{ success: boolean; removed: number }>('/chat/sessions')
  return data
}

// ============ 更新日志 ============

export async function getChangelog(): Promise<ReleaseNotesResponse> {
  const { data } = await api.get<ReleaseNotesResponse>('/changelog')
  return data
}

// ============ 每日用量统计 ============

export async function getDailyUsage(filter?: UsageLogFilter): Promise<DailySummary[]> {
  const params: Record<string, string | number> = {}
  if (filter?.apiKeyId != null) params.api_key_id = filter.apiKeyId
  if (filter?.model) params.model = filter.model
  if (filter?.ip) params.ip = filter.ip
  Object.assign(params, accountFilter(filter?.credentialId), sourceFilter(filter?.source))
  const { data } = await api.get<DailySummary[]>('/usage/daily', {
    params: Object.keys(params).length > 0 ? params : undefined,
  })
  return data
}

export async function getDailyUsageRecords(
  date: string,
  page: number,
  pageSize: number,
  filter?: UsageLogFilter,
): Promise<UsageRecordsResponse> {
  const params: Record<string, string | number> = { page, page_size: pageSize }
  if (filter?.apiKeyId != null) params.api_key_id = filter.apiKeyId
  if (filter?.model) params.model = filter.model
  if (filter?.ip) params.ip = filter.ip
  Object.assign(params, accountFilter(filter?.credentialId), sourceFilter(filter?.source))
  const { data } = await api.get<UsageRecordsResponse>(
    `/usage/daily/${date}/records`,
    { params }
  )
  return data
}

// 获取 CST 闭区间 [from, to] 的原始请求记录（降序保留最新 10000 条后分页，可选按 API Key / 账号过滤）
export async function getUsageRecordsByRange(
  from: string,
  to: string,
  page: number,
  pageSize: number,
  filter?: UsageLogFilter,
): Promise<UsageRecordsResponse> {
  const params: Record<string, string | number> = { from, to, page, page_size: pageSize }
  if (filter?.apiKeyId != null) params.api_key_id = filter.apiKeyId
  if (filter?.model) params.model = filter.model
  if (filter?.ip) params.ip = filter.ip
  Object.assign(params, accountFilter(filter?.credentialId), sourceFilter(filter?.source))
  const { data } = await api.get<UsageRecordsResponse>('/usage/records', {
    params,
  })
  return data
}

// 按模型聚合的全量用量（日汇总口径，仅含已完成请求）；不传 from/to 即不限日期
export async function getUsageByModel(
  from?: string,
  to?: string,
  filter?: UsageLogFilter,
): Promise<ModelUsage[]> {
  const params: Record<string, string | number> = {}
  if (from && to) {
    params.from = from
    params.to = to
  }
  if (filter?.apiKeyId != null) params.api_key_id = filter.apiKeyId
  if (filter?.model) params.model = filter.model
  if (filter?.ip) params.ip = filter.ip
  Object.assign(params, accountFilter(filter?.credentialId), sourceFilter(filter?.source))
  const { data } = await api.get<ModelUsage[]>('/usage/by-model', { params })
  return data
}

/** 当前筛选范围内出现过的模型（归一化去重；不携带 model 参数） */
export async function getUsageModels(
  from?: string,
  to?: string,
  filter?: UsageLogFilter,
): Promise<string[]> {
  const params: Record<string, string | number> = {}
  if (from && to) {
    params.from = from
    params.to = to
  }
  if (filter?.apiKeyId != null) params.api_key_id = filter.apiKeyId
  if (filter?.ip) params.ip = filter.ip
  Object.assign(params, accountFilter(filter?.credentialId), sourceFilter(filter?.source))
  const { data } = await api.get<string[]>('/usage/models', { params })
  return data
}

export async function getUsageIps(from: string, to: string, filter: UsageLogFilter): Promise<string[]> {
  const params: Record<string, string | number> = { from, to }
  if (filter.apiKeyId != null) params.api_key_id = filter.apiKeyId
  if (filter.model) params.model = filter.model
  Object.assign(params, accountFilter(filter.credentialId), sourceFilter(filter.source))
  const { data } = await api.get<string[]>('/usage/ips', { params })
  return data
}

// ============ 失败日志 ============

export async function getFailureLogs(
  id: number,
  page: number,
  pageSize: number
): Promise<FailureLogsResponse> {
  const { data } = await api.get<FailureLogsResponse>(
    `/credentials/${id}/failure-logs`,
    { params: { page, page_size: pageSize } }
  )
  return data
}

// ============ 限流日志 ============

export async function getThrottleLogs(
  id: number,
  page: number,
  pageSize: number
): Promise<ThrottleLogsResponse> {
  const { data } = await api.get<ThrottleLogsResponse>(
    `/credentials/${id}/throttle-logs`,
    { params: { page, page_size: pageSize } }
  )
  return data
}

// ============ IP 归属地 ============

export async function getGeoBatch(ips: string[], signal: AbortSignal) {
  const { data, headers } = await api.get<Record<string, { country: string; regionName: string; city: string } | null>>(
    '/geo/batch',
    { params: { ips: ips.join(',') }, signal }
  )
  return { data, updating: headers['x-geo-updating'] === '1' }
}

// ============ UI 界面偏好 ============

export async function getUiPreferences(): Promise<UiPreferences> {
  const { data } = await api.get<UiPreferences>('/ui-preferences')
  return data
}

export async function updateUiPreferences(payload: UpdateUiPreferencesRequest): Promise<UiPreferences> {
  const { data } = await api.put<UiPreferences>('/ui-preferences', payload)
  return data
}

// ============ Kiro OAuth 登录 ============

/** 生成 Kiro Social 登录授权链接 */
export async function startKiroSocialLogin(): Promise<StartKiroSocialLoginResponse> {
  const { data } = await api.post<StartKiroSocialLoginResponse>(
    '/credentials/kiro/social/auth-url',
    {}
  )
  return data
}

/** 用粘贴的回调 URL 完成 Kiro Social 登录 */
export async function finishKiroSocialLogin(
  req: FinishKiroSocialLoginRequest
): Promise<AddCredentialResponse> {
  const { data } = await api.post<AddCredentialResponse>('/credentials/kiro/social/exchange', req)
  return data
}

/** 发起 Kiro 设备码登录 */
export async function startKiroDeviceLogin(
  req: StartKiroDeviceLoginRequest
): Promise<StartKiroDeviceLoginResponse> {
  const { data } = await api.post<StartKiroDeviceLoginResponse>('/credentials/kiro/device/start', req)
  return data
}

/** 轮询 Kiro 设备码授权结果 */
export async function pollKiroDeviceLogin(
  req: KiroDevicePollRequest
): Promise<KiroDevicePollResponse> {
  const { data } = await api.post<KiroDevicePollResponse>('/credentials/kiro/device/poll', req)
  return data
}

// ============ 模型数 ============

/** 批量刷新账号模型数缓存（只处理缺失或已过期的账号） */
export async function refreshModelCounts(): Promise<{ success: boolean; updated: number; failed: number }> {
  const { data } = await api.post<{ success: boolean; updated: number; failed: number }>(
    '/credentials/model-counts',
    {}
  )
  return data
}
