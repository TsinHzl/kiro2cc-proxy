// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { IDC_AUTH_HINTS, inferAuthMethod, SOCIAL_AUTH_HINTS } from './import-auth.ts'

interface Token {
  clientIdHash: string
  refreshToken: string
  provider?: string
  authRegion?: string
  apiRegion?: string
  profileArn?: string
}

interface Client {
  name: string
  clientId: string
  clientSecret: string
}

export interface KiroFiles {
  token?: Token
  client?: Client
}

export type ImportFile = { name: string; data: unknown }

function text(value: unknown) {
  return typeof value === 'string' ? value.trim() : ''
}

const hashPattern = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i

/** 只识别原生 IdC 文件。带完整客户端凭证的扁平 JSON、KAM 与 Social 仍走原入口。 */
function identify({ name, data }: ImportFile) {
  if (!data || typeof data !== 'object' || Array.isArray(data)) return
  const o = data as Record<string, unknown>
  if (o.accounts || o.credentials) return
  const clientId = text(o.clientId)
  const clientSecret = text(o.clientSecret)
  const auth = text(o.authMethod).toLowerCase()
  const refreshToken = text(o.refreshToken)
  // 仅凭缓存文件名不能判定为 IdC。保留未声明 authMethod 的第三方登录。
  if (!auth && refreshToken) {
    if (SOCIAL_AUTH_HINTS.includes(text(o.provider).toLowerCase())) return
    const method = inferAuthMethod({
      clientId, clientSecret, tokenEndpoint: text(o.tokenEndpoint), issuerUrl: text(o.issuerUrl),
    })
    if (method === 'external_idp') return
  }
  const isIdc = !auth || IDC_AUTH_HINTS.includes(auth)
  if (isIdc && !(clientId && clientSecret) &&
      (o.clientIdHash !== undefined || name.toLowerCase() === 'kiro-auth-token.json')) {
    const clientIdHash = text(o.clientIdHash).toLowerCase()
    if (!hashPattern.test(clientIdHash) || !refreshToken) return 'invalidToken'
    return { token: {
      clientIdHash, refreshToken,
      provider: text(o.provider) || undefined,
      authRegion: text(o.authRegion) || text(o.region) || undefined,
      apiRegion: text(o.apiRegion) || undefined,
      profileArn: text(o.profileArn) || undefined,
    } }
  }
  if (!('refreshToken' in o) && (clientId || clientSecret || hashPattern.test(name.replace(/\.json$/i, '')))) {
    if (!/\.json$/i.test(name) || !hashPattern.test(name.slice(0, -5)) || !clientId || !clientSecret) {
      return 'invalidClient'
    }
    return { client: { name, clientId, clientSecret } }
  }
}

export type KiroIssue = 'invalidToken' | 'invalidClient' | 'mixed' | 'multiple' | 'mismatch'

/** null 表示普通导入。仅按文件名配对，不能依据文件顺序或目录中唯一的客户端文件猜测。 */
export function pairKiroFiles(files: ImportFile[], pending?: KiroFiles):
  { files: KiroFiles; issue?: KiroIssue } | null {
  const parts = files.map(identify)
  if (!pending && !parts.some(Boolean)) return null
  if (parts.some(part => !part)) return { files: pending ?? {}, issue: 'mixed' }

  const next = { ...pending }
  let issue: KiroIssue | undefined
  for (const part of parts) {
    if (typeof part === 'string') {
      if (issue) return { files: pending ?? {}, issue: 'multiple' }
      issue = part
      continue
    }
    if (part?.token) {
      if (next.token) return { files: pending ?? {}, issue: 'multiple' }
      next.token = part.token
    }
    if (part?.client) {
      if (next.client) return { files: pending ?? {}, issue: 'multiple' }
      next.client = part.client
    }
  }
  if (issue) {
    if ((issue === 'invalidClient' && next.client) || (issue === 'invalidToken' && next.token)) {
      return { files: pending ?? {}, issue: 'multiple' }
    }
    return { files: next, issue }
  }
  if (next.token && next.client && !matches(next.token, next.client)) {
    return { files: { token: next.token }, issue: 'mismatch' }
  }
  return { files: next }
}

function isValidJson(input: string) {
  try {
    JSON.parse(input)
    return true
  } catch {
    return false
  }
}

/** 仅建议移除一个可明确定位的尾逗号，不能改动字符串里的内容。 */
export function suggestCommaFix(input: string) {
  const matches = input.matchAll(/,(?=\s*[}\]])/g)
  const comma = matches.next().value
  if (!comma || !matches.next().done || isValidJson(input)) return
  const prefix = input.slice(0, comma.index)
  const corrected = prefix + input.slice(comma.index + 1)
  if (isValidJson(corrected)) return { corrected, line: prefix.split('\n').length }
}

function matches(token: Token, client: Client) {
  return client.name.toLowerCase() === token.clientIdHash + '.json'
}

/** 仅转交导入接口需要的字段，不能让注册文件的 expiresAt 等覆盖登录信息。 */
export function toIdcCredential({ token, client }: KiroFiles) {
  if (!token || !client || !matches(token, client)) return
  const { refreshToken, provider, authRegion, apiRegion, profileArn } = token
  return {
    authMethod: 'idc', refreshToken, provider, authRegion, apiRegion, profileArn,
    clientId: client.clientId, clientSecret: client.clientSecret,
  }
}
