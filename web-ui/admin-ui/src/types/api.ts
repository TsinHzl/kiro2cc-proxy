// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 凭据状态响应
export interface CredentialsStatusResponse {
  total: number
  available: number
  currentId: number
  credentials: CredentialStatusItem[]
}

// 单个凭据状态
export interface CredentialStatusItem {
  /** 该账号支持的模型数量（后台缓存；未知时缺省） */
  modelCount?: number
  id: number
  priority: number
  disabled: boolean
  failureCount: number
  isCurrent: boolean
  expiresAt: string | null
  /** 账号添加时间（RFC3339；旧账号为首次加载补写值） */
  createdAt?: string | null
  authMethod: string | null
  hasProfileArn: boolean
  /** OIDC Client ID（IdC / external_idp；非机密，编辑弹窗只读展示） */
  clientId?: string
  /** Profile ARN（非机密，编辑弹窗只读展示） */
  profileArn?: string
  /** 账号级 Machine ID（非机密，编辑弹窗只读展示） */
  machineId?: string
  email?: string
  nickname?: string
  /** 登录来源 / IdP 标识（social 账号为 Google / GitHub；external_idp 为 AzureAD 等） */
  provider?: string
  /** 账号级 Auth Region（未配置时回退全局） */
  authRegion?: string
  /** 账号级 API Region（未配置时回退全局） */
  apiRegion?: string
  refreshTokenHash?: string
  successCount: number
  lastUsedAt: string | null
  hasProxy: boolean
  proxyUrl?: string
  /** 账号级 thinking adaptive 注入开关（客户端请求 thinking: adaptive 时按此开关注入 Kiro） */
  thinkingAdaptive: boolean
  /** 账号级每分钟请求上限（0 = 不限） */
  maxRpm: number
  /** 账号级按套餐百分比保留底线（可选，范围 (0, 100)） */
  reservePercent?: number
  /** 账号级按固定 credits 保留底线（可选，范围 > 0） */
  reserveCredits?: number
  healthStatus: 'healthy' | 'warning' | 'degraded' | 'unhealthy' | 'disabled'
  throttleCount: number
  /**
   * 禁用原因；与 `disabled` 配套使用。
   * - quota_exceeded：上游 402 MONTHLY_REQUEST_COUNT 触发，跨自然月自动恢复
   * - quota_limit_reached：触达账号自定义保留底线（reservePercent / reserveCredits），跨周期自动恢复
   * - 其他：手动 / 连续失败 / refreshToken 撤销 等需人工介入
   */
  disabledReason?:
    | 'manual'
    | 'too_many_failures'
    | 'quota_exceeded'
    | 'quota_limit_reached'
    | 'invalid_refresh_token'
    | 'too_many_refresh_failures'
}

// 余额响应
export interface BalanceResponse {
  id: number
  subscriptionTitle: string | null
  currentUsage: number
  usageLimit: number
  remaining: number
  usagePercentage: number
  nextResetAt: number | null
  /** 主配额已用（无 breakdown 时缺失） */
  baseUsage?: number
  /** 主配额上限 */
  baseLimit?: number
  /** 免费试用额度（仅 ACTIVE 时返回） */
  freeTrial?: FreeTrialBalance
  /** 生效奖励列表（仅 ACTIVE） */
  bonuses?: BonusBalance[]
  /** 资源计费详情 */
  resourceDetail?: ResourceDetailBalance
  /** 原始订阅类型（Q_DEVELOPER_STANDALONE_PRO 等） */
  subscriptionType?: string
  /** 是否可升级 */
  upgradeCapable?: boolean
  /** 用户 ID（d-xxxx 长格式） */
  userId?: string
}

// 免费试用额度分解
export interface FreeTrialBalance {
  currentUsage: number
  usageLimit: number
  expiresAt: number | null
}

// 生效奖励额度
export interface BonusBalance {
  code: string
  name: string
  currentUsage: number
  usageLimit: number
  expiresAt: number | null
  status: string
}

// 资源计费详情
export interface ResourceDetailBalance {
  resourceType?: string
  unit?: string
  currency?: string
  overageRate?: number
}

// 成功响应
export interface SuccessResponse {
  success: boolean
  message: string
}

// 请求类型
export interface SetDisabledRequest {
  disabled: boolean
  onlyIfChanged?: boolean
}

export interface SetPriorityRequest {
  priority: number
}

// 添加凭据请求
export interface AddCredentialRequest {
  refreshToken: string
  authMethod?: 'social' | 'idc' | 'external_idp'
  email?: string
  nickname?: string
  clientId?: string
  clientSecret?: string
  profileArn?: string
  priority?: number
  disabled?: boolean
  authRegion?: string
  apiRegion?: string
  machineId?: string
  proxyUrl?: string
  proxyUsername?: string
  proxyPassword?: string
  /** external_idp 账号的 token 刷新端点 */
  tokenEndpoint?: string
  /** external_idp 账号的 OAuth2 scope（需含 offline_access） */
  scopes?: string
  /** external_idp 账号的 issuer（KAM 导出字段，用于校验/推导 tokenEndpoint） */
  issuerUrl?: string
  /** 登录来源 / IdP 标识（social 账号：Google / GitHub；external_idp：AzureAD 等） */
  provider?: string
}

// 更新凭据请求
export interface UpdateCredentialRequest {
  refreshToken?: string
  authMethod?: string
  email?: string
  nickname?: string
  clientId?: string
  clientSecret?: string
  profileArn?: string
  authRegion?: string
  apiRegion?: string
  machineId?: string
  proxyUrl?: string
  proxyUsername?: string
  proxyPassword?: string
  /** 登录来源 / IdP 标识（social 账号：Google / GitHub；空串清除该字段） */
  provider?: string
  /** 账号级 thinking adaptive 注入开关（可选，不传则不更新该字段） */
  thinkingAdaptive?: boolean
  /** 账号级每分钟请求上限（可选，0 = 不限，热生效） */
  maxRpm?: number
  /** 账号级按套餐百分比保留底线（不传不改；null 清除；(0, 100) 设置） */
  reservePercent?: number | null
  /** 账号级按固定 credits 保留底线（不传不改；null 清除；> 0 设置） */
  reserveCredits?: number | null
}

// 添加凭据响应
export interface AddCredentialResponse {
  success: boolean
  message: string
  credentialId: number
  email?: string
}

// API Key 类型
export interface ApiKeyItem {
  id: number
  key: string
  name: string
  enabled: boolean
  createdAt: string
  expiresAt: string | null
  spendingLimit: number | null
  limitUnit: 'usd' | 'credits'
  durationDays: number | null
  activatedAt: string | null
  boundCredentialIds?: number[]
  boundCodexIds?: number[]
}

export interface CreateApiKeyRequest {
  name: string
  expiresAt?: string | null
  spendingLimit?: number | null
  limitUnit?: 'usd' | 'credits'
  durationDays?: number | null
  boundCredentialIds?: number[] | null
  boundCodexIds?: number[] | null
}

export interface UpdateApiKeyRequest {
  name?: string
  enabled?: boolean
  expiresAt?: string | null
  spendingLimit?: number | null
  limitUnit?: 'usd' | 'credits'
  durationDays?: number | null
  boundCredentialIds?: number[] | null
  boundCodexIds?: number[] | null
}

// API Key 用量汇总
export interface UsageSummary {
  apiKeyId: number
  totalRequests: number
  totalInputTokens: number
  totalOutputTokens: number
  totalCost: number
  totalCredits: number
  totalCreditsSaved?: number
  todayCredits?: number
  last30DaysCredits?: number
  byModel: ModelUsage[]
}

export interface ModelUsage {
  model: string
  requests: number
  inputTokens: number
  outputTokens: number
  cost: number
  credits: number
  kiroCredits: number | null
  creditsSaved: number
}

// 支持的模型条目（字段名与后端 Model 结构体保持一致，非 camelCase）
export interface ModelItem {
  id: string
  object: string
  created: number
  owned_by: string
  display_name: string
  type: string
  max_tokens: number
  rate_multiplier?: number | null
  /** 模型发布日期（YYYY-MM-DD）；未登记为 null，前端据此实时计算「最近新增」标记 */
  released_at?: string | null
  /** 官方模型描述；上游未返回或回退静态表时为 null */
  description?: string | null
  /** 上游声明的输入模态（`TEXT` / `IMAGE`）；上游未返回或回退静态表时为空数组 */
  input_types?: string[]
  /** 公开定价（美元 / 百万 tokens）；仅用于展示，智能路由伪模型为 null */
  pricing?: ModelPricing | null
}

export interface ModelPricing {
  input: number
  cacheRead: number
  output: number
}

export interface ModelsResponse {
  object: string
  data: ModelItem[]
}

// 对话会话（后端 chat_session.rs；消息结构由前端 playground/types.ts 定义，后端不解析）
export interface ChatSessionMeta {
  id: string
  title: string
  createdAt: number
  updatedAt: number
  pinned?: boolean
  messageCount: number
}

export interface ChatSession<M = unknown> extends Omit<ChatSessionMeta, 'messageCount'> {
  messages: M[]
}

/** 会话搜索结果（后端 ChatSessionSearchHit）：元数据 + 命中位置 */
export interface ChatSessionSearchHit extends ChatSessionMeta {
  matched: 'title' | 'content'
  /** 命中片段；标题命中时为空字符串 */
  snippet: string
  /** 片段内命中词起始下标（字符数），标题命中为 null */
  snippetStart: number | null
  /** 片段内命中词长度（字符数），标题命中为 null */
  snippetLen: number | null
}

// 更新日志（字段名与后端 AdminReleaseNote 结构体保持一致，非 camelCase）
export interface BilingualText {
  zh: string
  en: string
}

export interface ReleaseNoteGroup {
  title_zh: string
  title_en: string
  items: BilingualText[]
}

export interface ReleaseNote {
  version: string
  is_latest: boolean
  groups: ReleaseNoteGroup[]
}

export interface ReleaseNotesResponse {
  object: string
  data: ReleaseNote[]
}

// RPM 实时监控
export interface RpmSnapshot {
  global: number
  byCredential: Record<string, number>
  byApiKey: Record<string, number>
}

// 单条原始请求记录
export interface UsageRecord {
  /** API Key ID（0 表示主密钥） */
  apiKeyId?: number
  /** API Key 名称（仅管理端返回） */
  apiKeyName?: string
  /** API Key 脱敏串（仅管理端返回） */
  apiKeyMasked?: string
  model: string
  inputTokens: number
  outputTokens: number
  estimatedCost: number
  creditsUsed?: number
  creditsSaved?: number
  cacheReadInputTokens?: number
  cacheCreationInputTokens?: number
  createdAt: string
  credentialId?: number
  credentialLabel?: string
  clientIp?: string
  effort?: string
  firstTokenMs?: number
  durationMs?: number
  thinkingTokenCount?: number
  isStream?: boolean
  userAgent?: string
  /** 请求结果；缺省表示正常完成（含旧数据） */
  outcome?: UsageOutcome
  /** 失败原因（仅 failed 记录，仅管理端返回） */
  errorMessage?: string
  /** 入口协议：anthropic / openai；缺省表示旧数据 */
  protocol?: ApiProtocol
  /** 模型公开定价（仅管理端返回，未收录模型缺省） */
  pricing?: ModelPricing | null
  /** 由 Codex 账号池处理：没有 Kiro credits，界面只展示美元估算 */
  isCodex?: boolean
}

/** 请求入口协议 */
export type ApiProtocol = 'anthropic' | 'openai'

/** 非完成的请求结果：失败 / 客户端取消 */
export type UsageOutcome = 'failed' | 'client_aborted'

// 分页原始记录响应
export interface UsageRecordsResponse {
  records: UsageRecord[]
  total: number
  page: number
  pageSize: number
  totalPages: number
}

// 用量来源：Kiro 与 Codex 的账号 ID 空间互相独立，由记录是否带 codex 字段区分
export type UsageSource = 'kiro' | 'codex'

// 使用日志过滤条件（按 API Key / 账号 / 来源 / 归一化模型名过滤）
export interface UsageLogFilter {
  apiKeyId?: number | null
  /** 界面选择值：Kiro 为正，Codex 为负；仅在请求边界转换为各自的参数。 */
  credentialId?: number | null
  /** 来源过滤；null / 未传表示不按来源过滤 */
  source?: UsageSource | null
  /** 已归一化的模型名；null / 未传表示不按模型过滤 */
  model?: string | null
  ip?: string | null
}

// 每日用量汇总
export interface DailySummary {
  date: string          // "2026-05-21" CST (UTC+8)，与 get_daily_summaries() 的聚合口径一致
  totalRequests: number
  totalCost: number
  totalCredits: number
  totalCreditsSaved?: number
  totalInputTokens: number      // 累计输入 tokens（含 cache 命中部分）
  totalOutputTokens: number
  totalCacheReadTokens: number  // 累计 cache 命中的输入 tokens
}

// 单账号全部留存记录的用量汇总（后端 /credentials/:id/usage/summary，不限日期）
export interface CredentialUsageSummary {
  credentialId: number
  totalRequests: number
  totalInputTokens: number
  totalOutputTokens: number
  totalCost: number
  totalCredits: number
  totalCreditsSaved?: number
  totalCacheReadTokens: number
}

// 单账号在某 CST 日期的用量汇总（后端 /credentials/:id/usage/today）
export interface CredentialDaySummary {
  date: string           // "2026-06-26" CST (UTC+8)
  credentialId: number
  totalRequests: number
  totalInputTokens: number
  totalOutputTokens: number
  totalCost: number
  totalCredits: number
  totalCreditsSaved?: number
}

// 单账号在 CST 最近 N 天（含今日）的用量汇总（后端 /credentials/:id/usage/7days、/30days）
export interface CredentialRangeSummary {
  credentialId: number
  fromDate: string       // "2026-10-16" CST，区间起始日（含）
  toDate: string         // 区间结束日（含），恒为今日
  totalRequests: number
  totalInputTokens: number
  totalOutputTokens: number
  totalCost: number
  totalCredits: number
  totalCreditsSaved?: number
}

// 单账号用量详情统计（后端 /credentials/:id/usage/stats）
export interface CredentialUsageDayStat {
  date: string
  requests: number
  inputTokens: number
  outputTokens: number
  cacheReadTokens: number
  credits: number
  creditsSaved: number
}

export interface CredentialUsageTodayStat {
  date: string
  requests: number
  inputTokens: number
  outputTokens: number
  credits: number
}

export interface CredentialUsageHighlightDay {
  date: string
  requests: number
  credits: number
}

export interface CredentialUsageModelStat {
  model: string
  requests: number
  inputTokens: number
  outputTokens: number
  cacheReadTokens: number
  credits: number
  creditsSaved: number
}

export interface CredentialUsageKeyStat {
  apiKeyId: number
  apiKeyName: string | null
  apiKeyMasked: string | null
  requests: number
  inputTokens: number
  outputTokens: number
  credits: number
}

export interface UsageQualityStats {
  completedRequests: number
  failedRequests: number
  clientAbortedRequests: number
  errorRate: number
  avgDurationMs: number
  avgFirstTokenMs: number
  p95DurationMs: number
  durationSamples: number
  firstTokenSamples: number
  streamRequests: number
  streamRate: number
  thinkingTokens: number
  thinkingTokenRate: number
}

export interface CredentialUsageStats {
  credentialId: number
  periodDays: number
  fromDate: string
  toDate: string
  activeDays: number
  totalRequests: number
  totalInputTokens: number
  totalOutputTokens: number
  totalCacheReadTokens: number
  totalCredits: number
  totalCreditsSaved: number
  cacheHitRate: number
  avgDailyRequests: number
  avgDailyTokens: number
  avgDailyCredits: number
  today: CredentialUsageTodayStat
  highestCreditsDay: CredentialUsageHighlightDay | null
  highestRequestDay: CredentialUsageHighlightDay | null
  history: CredentialUsageDayStat[]
  models: CredentialUsageModelStat[]
  byApiKey: CredentialUsageKeyStat[]
  quality: UsageQualityStats
}

// 单条限流日志记录
export interface ThrottleLogRecord {
  credentialId: number
  requestType: string
  statusCode: number
  responseBody: string
  createdAt: string
}

// 限流日志分页响应
export interface ThrottleLogsResponse {
  records: ThrottleLogRecord[]
  total: number
  page: number
  pageSize: number
  totalPages: number
}

// 单条失败日志记录
export interface FailureLogRecord {
  credentialId: number
  requestType: string
  statusCode: number
  responseBody: string
  createdAt: string
}

// 失败日志分页响应
export interface FailureLogsResponse {
  records: FailureLogRecord[]
  total: number
  page: number
  pageSize: number
  totalPages: number
}

// 单个 dump 文件元数据（后端 /dump-kiro-body/files，字段为 camelCase 序列化）
export interface DumpFileMeta {
  name: string
  sizeBytes: number
  /** 取文件名内毫秒时间戳，不取文件系统 mtime（后端决策 9） */
  createdAtMs: number
}

// dump 文件清单响应（后端 /dump-kiro-body/files）
export interface DumpFilesResponse {
  files: DumpFileMeta[]
  totalBytes: number
  /** 后端保留的 dump 文件数上限，用于向管理员展示滚动清理语义 */
  maxFiles: number
  /** 归档总量上限，前端据此判断是否提示截断，不硬编码阈值 */
  maxArchiveBytes: number
}

// 清空 dump 落盘文件响应（后端 DELETE /dump-kiro-body/files）
export interface DumpClearResponse {
  deleted: number
}

// Admin UI 界面偏好（服务端持久化，跨设备同步）
export interface UiPreferences {
  adminSidebarCollapsed: boolean
  chatSidebarOpen: boolean
}

// 局部更新 Admin UI 界面偏好请求
export interface UpdateUiPreferencesRequest {
  adminSidebarCollapsed?: boolean
  chatSidebarOpen?: boolean
}

// ============ Kiro OAuth 登录 ============

/** Social 登录发起响应 */
export interface StartKiroSocialLoginResponse {
  authUrl: string
  session: string
  redirectUri: string
}

/** Social 登录完成请求 */
export interface FinishKiroSocialLoginRequest {
  callbackUrl: string
}

/** 设备码登录发起请求 */
export interface StartKiroDeviceLoginRequest {
  startUrl?: string
  region?: string
}

/** 设备码登录发起响应 */
export interface StartKiroDeviceLoginResponse {
  session: string
  userCode: string
  verificationUriComplete: string
  /** 建议轮询间隔（秒） */
  interval: number
  /** 剩余有效期（秒，字符串） */
  expiresAt: string
}

/** 设备码轮询请求 */
export interface KiroDevicePollRequest {
  session: string
}

/** 设备码轮询响应 */
export interface KiroDevicePollResponse {
  status: 'pending' | 'completed'
  interval: number
  /** 上游要求降低轮询频率（增量由前端计算） */
  slowDown: boolean
  credentialId?: number
  message?: string
}
