// Copyright (c) 2026 Harllan He. Licensed under MIT.

export interface AuthStorage {
  getApiKey: () => string | null
  removeApiKey: () => void
}

/**
 * 判断错误是否为 HTTP 401 未认证错误（兼容 AxiosError 与带 status 字段的错误）
 */
export function isUnauthorizedError(error: unknown): boolean {
  if (!error || typeof error !== 'object') return false
  const err = error as { response?: { status?: unknown }; status?: unknown }
  return err.response?.status === 401 || err.status === 401
}

/**
 * 从 Axios 错误的请求配置中提取本次请求实际携带的 x-api-key
 */
export function extractSentApiKey(error: unknown): string | null {
  if (!error || typeof error !== 'object') return null
  const headers = (error as { config?: { headers?: unknown } }).config?.headers
  if (!headers || typeof headers !== 'object') return null

  if ('get' in headers && typeof (headers as { get?: unknown }).get === 'function') {
    const value = (headers as { get: (name: string) => unknown }).get('x-api-key')
    return typeof value === 'string' && value.length > 0 ? value : null
  }

  for (const [key, value] of Object.entries(headers as Record<string, unknown>)) {
    if (key.toLowerCase() === 'x-api-key' && typeof value === 'string' && value.length > 0) {
      return value
    }
  }
  return null
}

/**
 * 创建 401 未认证收敛处理器：
 * 1. 仅在本次 401 对应的 key 仍与当前存储一致时清除本地缓存，避免旧请求的迟到 401 误踢新会话；
 * 2. 对并发 401 去重，防止 Dashboard 挂载时多条并发请求同时触发多次退登与重复 toast。
 */
export function createUnauthorizedController(authStorage: AuthStorage) {
  let handler: (() => void) | null = null
  let notifiedForKey: string | null = null

  return {
    register(nextHandler: (() => void) | null) {
      handler = nextHandler
      if (!nextHandler) {
        notifiedForKey = null
      }
    },
    reset() {
      notifiedForKey = null
    },
    handleError(error: unknown): boolean {
      if (!isUnauthorizedError(error)) return false
      const currentKey = authStorage.getApiKey()
      if (!currentKey) return false

      const sentKey = extractSentApiKey(error)
      if (sentKey && sentKey !== currentKey) {
        return false
      }

      authStorage.removeApiKey()
      if (notifiedForKey === currentKey) {
        return false
      }
      notifiedForKey = currentKey
      handler?.()
      return true
    },
  }
}

/**
 * 启动期校验本地保存的管理员密码：
 * - 校验通过 → 进入主面板
 * - 返回 401 → 清除失效缓存，停留在登录页并提示
 * - 网络异常 / 5xx（如冷启动或后端临时不可达）→ 保留缓存并进入主面板，交给页面重试按钮处理
 */
export async function checkStoredAdminSession(
  authStorage: AuthStorage,
  verify: (apiKey: string) => Promise<void>,
): Promise<'authenticated' | 'invalid' | 'unauthenticated'> {
  const savedKey = authStorage.getApiKey()
  if (!savedKey) return 'unauthenticated'

  try {
    await verify(savedKey)
    return 'authenticated'
  } catch (error) {
    if (isUnauthorizedError(error)) {
      authStorage.removeApiKey()
      return 'invalid'
    }
    return 'authenticated'
  }
}
