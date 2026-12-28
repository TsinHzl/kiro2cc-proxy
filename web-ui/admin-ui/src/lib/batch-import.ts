// Copyright (c) 2026 Harllan He. Licensed under MIT.
import type { TFunction } from 'i18next'
import type {
  AddCredentialRequest, AddCredentialResponse, BalanceResponse, CredentialStatusItem, SuccessResponse,
} from '@/types/api'
import { normalizeImportProvider } from './account-state.ts'
import { sha256Hex } from './hash.ts'
import { inferAuthMethod, isExternalIdpAuthHint } from './import-auth.ts'
import { pairKiroFiles } from './kiro-import.ts'
import { extractErrorMessage } from './utils.ts'

export interface CredentialInput {
  refreshToken: string
  email?: string
  nickname?: string
  clientId?: string
  clientSecret?: string
  authMethod?: string
  region?: string
  authRegion?: string
  apiRegion?: string
  profileArn?: string
  priority?: number
  machineId?: string
  tokenEndpoint?: string
  scopes?: string
  /** IdP issuer（KAM 导出字段；用于后端校验/推导 tokenEndpoint） */
  issuerUrl?: string
  /** 登录来源（social：Google / GitHub；external_idp：AzureAD 等） */
  provider?: string
}

export type VerificationResult = {
  index: number
  tokenHash?: string
  error?: string
  usage?: string
  email?: string
  credentialId?: number
} & ({ status: 'failed'; input: CredentialInput } | {
  status:
    | 'pending'
    | 'verifying'
    | 'verified'
    | 'added_unverified'
    | 'activation_unknown'
    | 'duplicate'
    | 'creation_unknown'
})

interface ImportActions {
  t: TFunction
  addCredential: (request: AddCredentialRequest) => Promise<AddCredentialResponse>
  getBalance: (id: number) => Promise<BalanceResponse>
  setDisabled: (request: { id: number; disabled: boolean }) => Promise<SuccessResponse>
}

/** KAM 导出的单个账号项 → 导入用凭据 */
function kamAccountToCredential(a: Record<string, any>): CredentialInput {
  const rawProvider = typeof a.credentials?.provider === 'string' ? a.credentials.provider : undefined
  const idp = typeof a.idp === 'string' ? a.idp : undefined
  const authHint: string | undefined = a.credentials?.authMethod
  const looksExternalIdp =
    Boolean(a.credentials?.tokenEndpoint) || isExternalIdpAuthHint(authHint)

  return {
    refreshToken: a.credentials?.refreshToken,
    email: a.email || a.nickname,
    nickname: a.nickname || undefined,
    machineId: a.machineId,
    authRegion: a.credentials?.region,
    apiRegion: a.credentials?.apiRegion,
    authMethod: authHint,
    clientId: a.credentials?.clientId || undefined,
    clientSecret: a.credentials?.clientSecret || undefined,
    tokenEndpoint: a.credentials?.tokenEndpoint || undefined,
    scopes: a.credentials?.scopes || undefined,
    issuerUrl: a.credentials?.issuerUrl || undefined,
    profileArn: a.credentials?.profileArn || a.profileArn || undefined,
    // 登录来源：KAM 在 credentials.provider 与顶层 idp 两处都可能带。
    // - social：仅保留 Google / GitHub（BuilderId 由 authMethod 推断，不写入）；
    // - external_idp：provider 存的是 IdP 名称（AzureAD 等），不能走 social 归一化。
    provider: looksExternalIdp
      ? rawProvider?.trim() || idp?.trim() || 'AzureAD'
      : (normalizeImportProvider(rawProvider) ?? normalizeImportProvider(idp)),
  } as CredentialInput
}

/** 把单个文件解析出的 JSON 展开为账号项列表（KAM accounts / 数组 / 单个对象） */
export function extractAccountItems(parsed: unknown): unknown[] {
  if (Array.isArray(parsed)) return parsed
  const accounts = (parsed as { accounts?: unknown })?.accounts
  if (Array.isArray(accounts)) return accounts
  return [parsed]
}

// 不在解析阶段过滤记录，否则错误序号和成功计数都会偏移。
export function parseCredentials(parsed: unknown): CredentialInput[] {
  return extractAccountItems(parsed).map(item => {
    if (!item || typeof item !== 'object' || Array.isArray(item)) return { refreshToken: '' }
    const cred = 'credentials' in item ? kamAccountToCredential(item) : item as CredentialInput
    return typeof cred.refreshToken === 'string' ? cred : { ...cred, refreshToken: '' }
  })
}

function buildRequest(cred: CredentialInput, token: string, t: TFunction): AddCredentialRequest {
  const { priority = 0 } = cred
  if (!Number.isInteger(priority) || priority < 0 || priority > 0xffff_ffff) {
    throw new Error(t('credentials.invalidPriority'))
  }
  const clientId = cred.clientId?.trim() || undefined
  const clientSecret = cred.clientSecret?.trim() || undefined
  const tokenEndpoint = cred.tokenEndpoint?.trim() || undefined
  const issuerUrl = cred.issuerUrl?.trim() || undefined
  const scopes = cred.scopes?.trim() || undefined
  const profileArn = cred.profileArn?.trim() || undefined
  const authMethod = inferAuthMethod(cred)
  if ('clientIdHash' in cred && pairKiroFiles([{ name: '', data: cred }])) {
    throw new Error(t('credentials.idcRequiresBoth'))
  }

  if (authMethod === 'idc') {
    // idc 模式必须同时提供 clientId 和 clientSecret
    if (!clientId || !clientSecret) {
      throw new Error(t('credentials.idcRequiresBoth'))
    }
  } else if (authMethod === 'external_idp') {
    // Enterprise External IdP（Entra）公共客户端：没有 clientSecret，
    // 但 clientId / tokenEndpoint（或 issuerUrl）/ scopes / profileArn 缺一不可。
    if (!clientId) throw new Error(t('credentials.externalIdpRequiresClientId'))
    if (!tokenEndpoint && !issuerUrl) {
      throw new Error(t('credentials.externalIdpRequiresTokenEndpoint'))
    }
    if (!scopes) throw new Error(t('credentials.externalIdpRequiresScopes'))
    if (!profileArn) throw new Error(t('credentials.externalIdpRequiresProfileArn'))
  } else if (clientId || clientSecret) {
    throw new Error(t('credentials.idcRequiresBoth'))
  }

  return {
    refreshToken: token,
    authMethod,
    email: cred.email?.trim() || undefined,
    nickname: cred.nickname?.trim() || undefined,
    tokenEndpoint,
    scopes,
    issuerUrl,
    authRegion: cred.authRegion?.trim() || cred.region?.trim() || undefined,
    apiRegion: cred.apiRegion?.trim() || undefined,
    clientId,
    clientSecret: authMethod === 'external_idp' ? undefined : clientSecret,
    profileArn,
    priority,
    machineId: cred.machineId?.trim() || undefined,
    provider: cred.provider,
    disabled: true,
  }
}

// 重验沿用原账号 ID，但不继承上一次的错误或额度。
export async function verifyAccount(
  { index, credentialId, email, tokenHash }: VerificationResult,
  { getBalance, setDisabled, t }: ImportActions,
): Promise<VerificationResult> {
  if (!credentialId) throw new Error('Missing credential ID')
  const account = { index, credentialId, email, tokenHash }
  let usage: string
  try {
    const balance = await getBalance(credentialId)
    if (balance?.id !== credentialId ||
        !Number.isFinite(balance.currentUsage) || !Number.isFinite(balance.usageLimit)) {
      throw new Error(t('credentials.invalidBalance'))
    }
    usage = `${balance.currentUsage}/${balance.usageLimit}`
  } catch (error) {
    return {
      ...account, status: 'added_unverified',
      error: t('credentials.accountAddedVerificationFailed', { message: extractErrorMessage(error) }),
    }
  }
  try {
    const enabled = await setDisabled({ id: credentialId, disabled: false })
    if (enabled?.success !== true) throw new Error(t('credentials.invalidActivation'))
    return { ...account, status: 'verified', usage }
  } catch (error) {
    return {
      ...account, status: 'activation_unknown', usage,
      error: t('credentials.accountActivationUnknown', { message: extractErrorMessage(error) }),
    }
  }
}

// 创建任务不随 HTTP 连接断开而取消。只有管理接口明确拒绝时才能回填原凭证。
function rejectedBeforeCreation(error: unknown) {
  const response = (error as { response?: { status?: number; data?: { error?: { type?: string } } } })?.response
  return response?.status === 400 && response.data?.error?.type === 'invalid_request'
}

async function importAccount(
  index: number,
  input: CredentialInput,
  known: Map<string, string | undefined>,
  actions: ImportActions,
): Promise<VerificationResult> {
  const { t, addCredential } = actions
  const token = input.refreshToken.trim()
  if (!token) return { index, status: 'failed', input, error: t('credentials.emptyRefreshToken') }

  let request: AddCredentialRequest
  let tokenHash: string
  try {
    tokenHash = await sha256Hex(token)
    if (known.has(tokenHash)) {
      return { index, status: 'duplicate', email: known.get(tokenHash), error: t('credentials.duplicateSkipped') }
    }
    request = buildRequest(input, token, t)
  } catch (error) {
    return { index, status: 'failed', input, error: extractErrorMessage(error) }
  }

  let added: AddCredentialResponse | undefined
  try {
    added = await addCredential(request)
  } catch (error) {
    if (rejectedBeforeCreation(error)) {
      return { index, status: 'failed', input, error: extractErrorMessage(error) }
    }
  }

  // 结果未知时同样占用本批次的哈希，防止后续同一凭证再次发起创建。
  const email = typeof added?.email === 'string' ? added.email : request.email
  known.set(tokenHash, email)
  if (added?.success !== true || !Number.isSafeInteger(added.credentialId) || added.credentialId <= 0) {
    return { index, email, tokenHash, status: 'creation_unknown', error: t('credentials.checkCreation') }
  }
  return verifyAccount({ index, email, tokenHash, credentialId: added.credentialId, status: 'verifying' }, actions)
}

export function splitCorrections(results: VerificationResult[]) {
  const inputs: CredentialInput[] = []
  const indices: number[] = []
  const retained: VerificationResult[] = []
  for (const result of results) {
    if (result.status === 'failed') {
      inputs.push(result.input)
      indices.push(result.index)
    } else {
      retained.push(result)
    }
  }
  return { inputs, indices, retained }
}

const PROGRESS_INTERVAL_MS = 100
const YIELD_EVERY = 512

// 修正只替换可确认未创建的行，其他账号的 ID 和原始序号在整个弹窗会话内保留。
export async function importBatch(
  { inputs, indices, retained }: ReturnType<typeof splitCorrections>,
  existing: Pick<CredentialStatusItem, 'refreshTokenHash' | 'email'>[],
  actions: ImportActions,
  onProgress: (rows: VerificationResult[], completed: number) => void,
) {
  if (indices.length && inputs.length !== indices.length) return null
  const known = new Map<string, string | undefined>()
  for (const item of existing) {
    if (item.refreshTokenHash) known.set(item.refreshTokenHash, item.email || undefined)
  }
  for (const row of retained) {
    if (row.tokenHash) known.set(row.tokenHash, row.email)
  }
  const rows: VerificationResult[] = inputs.map((_, i) => ({
    index: indices[i] ?? i + 1, status: 'pending',
  }))
  rows.push(...retained)
  let lastProgress = 0
  for (const [i, input] of inputs.entries()) {
    if (i > 0 && i % YIELD_EVERY === 0) {
      await new Promise<void>(resolve => setTimeout(resolve, 0))
    }
    const { index } = rows[i]
    rows[i] = { index, status: 'verifying' }
    const now = performance.now()
    if (i === 0 || now - lastProgress >= PROGRESS_INTERVAL_MS) {
      lastProgress = now
      onProgress([...rows], i)
    }
    rows[i] = await importAccount(index, input, known, actions)
  }
  rows.sort((a, b) => a.index - b.index)
  onProgress(rows, inputs.length)
  return rows
}
