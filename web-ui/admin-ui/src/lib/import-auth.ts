// Copyright (c) 2026 Harllan He. Licensed under MIT.
/**
 * KAM 导入时的认证方式推断。
 *
 * KAM 的 external_idp 是公共客户端：有 clientId、没有 clientSecret。
 * 旧导入逻辑只看「clientId + clientSecret → idc，否则 social」，会把
 * external_idp 误判成 social；这里单独抽出纯函数，便于 node 测试覆盖。
 */

export const EXTERNAL_IDP_AUTH_HINTS = [
  'external_idp',
  'external-idp',
  'azuread',
  'entraid',
  'azure_ad',
]
export const IDC_AUTH_HINTS = ['idc', 'builder-id', 'builder_id', 'iam']
export const SOCIAL_AUTH_HINTS = ['social', 'google', 'github']

export interface AuthMethodInput {
  authMethod?: string
  clientId?: string
  clientSecret?: string
  tokenEndpoint?: string
  issuerUrl?: string
}

export type InferredAuthMethod = 'social' | 'idc' | 'external_idp'

/** authMethod 是否明确指向 External IdP（不区分大小写与常见别名） */
export function isExternalIdpAuthHint(authMethod?: string): boolean {
  return (
    typeof authMethod === 'string' &&
    EXTERNAL_IDP_AUTH_HINTS.includes(authMethod.trim().toLowerCase())
  )
}

/**
 * 推断 KAM 导出账号的认证方式。
 *
 * - 显式 external_idp / AzureAD / EntraID：external_idp
 * - 显式 idc / BuilderId / IAM：idc
 * - 显式 social：优先兼容旧行为（clientId + clientSecret → idc），
 *   其次识别 public client（tokenEndpoint/issuerUrl + clientId 且无 secret）；
 *   否则 social
 * - 未声明：clientId + clientSecret → idc；tokenEndpoint/issuerUrl + clientId
 *   且无 secret → external_idp；否则 social
 */
export function inferAuthMethod(cred: AuthMethodInput): InferredAuthMethod {
  const explicit = cred.authMethod?.trim().toLowerCase()
  const hasClientId = Boolean(cred.clientId?.trim())
  const hasClientSecret = Boolean(cred.clientSecret?.trim())
  const hasEndpoint = Boolean(cred.tokenEndpoint?.trim() || cred.issuerUrl?.trim())

  if (explicit && EXTERNAL_IDP_AUTH_HINTS.includes(explicit)) return 'external_idp'
  if (explicit && IDC_AUTH_HINTS.includes(explicit)) return 'idc'
  if (explicit && SOCIAL_AUTH_HINTS.includes(explicit)) {
    // 兼容旧导入：显式 social 但同时带 clientId + clientSecret 时按 idc 处理
    if (hasClientId && hasClientSecret) return 'idc'
    if (hasEndpoint && hasClientId) return 'external_idp'
    return 'social'
  }

  if (hasClientId && hasClientSecret) return 'idc'
  if (hasEndpoint && hasClientId) return 'external_idp'
  return 'social'
}
