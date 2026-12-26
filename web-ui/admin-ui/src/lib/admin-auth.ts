// Copyright (c) 2026 Harllan He. Licensed under MIT.

export interface AuthStorage {
  getApiKey: () => string | null
  removeApiKey: () => void
}

export interface WritableAuthStorage extends AuthStorage {
  setApiKey: (key: string) => void
}

export interface UnauthorizedController {
  register: (nextHandler: (() => void) | null) => void
  registerRateLimited: (nextHandler: ((seconds: number | null) => void) | null) => void
  reset: () => void
  beginKeyRotation: (key: string) => () => void
  handleError: (error: unknown) => boolean
  /** 429 锁定：通知回到登录页但不清除本地密码；返回 true 表示已通知 */
  handleRateLimited: (error: unknown) => boolean
}

/** 启动期校验遇到跨标签页并发改密时的最大重试次数 */
const MAX_SESSION_CHECK_ATTEMPTS = 3
/** Retry-After 允许的最大秒数（1 天）：超过则视为异常值忽略 */
const MAX_RETRY_AFTER_SECONDS = 86_400

function errorStatus(error: unknown): unknown {
  if (!error || typeof error !== 'object') return undefined
  const err = error as { response?: { status?: unknown }; status?: unknown }
  return err.response?.status ?? err.status
}

/**
 * 判断错误是否为 HTTP 401 未认证错误（兼容 AxiosError 与带 status 字段的错误）
 */
export function isUnauthorizedError(error: unknown): boolean {
  return errorStatus(error) === 401
}

/**
 * 判断错误是否为管理密码连续输错触发的锁定（HTTP 429）
 */
export function isRateLimitedError(error: unknown): boolean {
  if (errorStatus(error) !== 429) return false
  const response = (error as { response?: { data?: { error?: { type?: string } } } }).response
  return response?.data?.error?.type !== 'image_queue_full'
}

/**
 * 从 429 响应头 Retry-After（秒）读取剩余锁定时间；缺失或非法时返回 null
 */
export function retryAfterSeconds(error: unknown): number | null {
  if (!error || typeof error !== 'object') return null
  const headers = (error as { response?: { headers?: unknown } }).response?.headers
  if (!headers || typeof headers !== 'object') return null
  let raw: unknown
  if ('get' in headers && typeof (headers as { get?: unknown }).get === 'function') {
    raw = (headers as { get: (name: string) => unknown }).get('retry-after')
  } else {
    for (const [key, value] of Object.entries(headers as Record<string, unknown>)) {
      if (key.toLowerCase() === 'retry-after') {
        raw = value
        break
      }
    }
  }
  if (typeof raw !== 'number' && (typeof raw !== 'string' || !/^\d+$/.test(raw.trim()))) {
    return null
  }
  const seconds = Number(raw)
  if (!Number.isSafeInteger(seconds) || seconds <= 0) return null
  return Math.min(seconds, MAX_RETRY_AFTER_SECONDS)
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
 * 1. 仅在本次 401 实际携带的 x-api-key 与当前存储严格一致时清除本地缓存，避免旧请求或无头请求的迟到 401 误踢新会话；
 * 2. 支持改密窗口期暂缓对旧密码的并发 401 退登（防止服务端切密后后台轮询先返回 401 误踢会话）；
 * 3. 对并发 401 去重，防止 Dashboard 挂载时多条并发请求同时触发多次退登与重复 toast。
 */
export function createUnauthorizedController(authStorage: AuthStorage): UnauthorizedController {
  let handler: (() => void) | null = null
  let rateLimitedHandler: ((seconds: number | null) => void) | null = null
  let notifiedForKey: string | null = null
  let notifiedRateLimitAt = 0
  const rotatingKeyCounts = new Map<string, number>()

  return {
    register(nextHandler: (() => void) | null) {
      handler = nextHandler
      if (!nextHandler) {
        notifiedForKey = null
      }
    },
    registerRateLimited(nextHandler: ((seconds: number | null) => void) | null) {
      rateLimitedHandler = nextHandler
    },
    reset() {
      notifiedForKey = null
      notifiedRateLimitAt = 0
    },
    beginKeyRotation(key: string) {
      rotatingKeyCounts.set(key, (rotatingKeyCounts.get(key) ?? 0) + 1)
      let active = true
      return () => {
        if (!active) return
        active = false
        const next = (rotatingKeyCounts.get(key) ?? 0) - 1
        if (next <= 0) {
          rotatingKeyCounts.delete(key)
        } else {
          rotatingKeyCounts.set(key, next)
        }
      }
    },
    handleError(error: unknown): boolean {
      if (!isUnauthorizedError(error)) return false
      const currentKey = authStorage.getApiKey()
      if (!currentKey) return false

      const sentKey = extractSentApiKey(error)
      if (sentKey !== currentKey) {
        return false
      }

      if (rotatingKeyCounts.has(currentKey)) {
        return false
      }

      if (notifiedForKey === currentKey) {
        return false
      }
      notifiedForKey = currentKey
      authStorage.removeApiKey()
      handler?.()
      return true
    },
    handleRateLimited(error: unknown): boolean {
      if (!isRateLimitedError(error)) return false
      const currentKey = authStorage.getApiKey()
      if (!currentKey) return false
      const sentKey = extractSentApiKey(error)
      if (sentKey !== currentKey) return false
      if (rotatingKeyCounts.has(currentKey)) return false
      // 并发 429 去重：短时间内同一锁定只通知一次（返回登录页并展示倒计时）
      const now = Date.now()
      if (notifiedRateLimitAt && now - notifiedRateLimitAt < 2000) return false
      notifiedRateLimitAt = now
      rateLimitedHandler?.(retryAfterSeconds(error))
      return true
    },
  }
}

/**
 * 包装修改管理员密码的请求：
 * 1. 请求在途期间暂缓对旧密码的并发 401 退登；
 * 2. 成功后仅在当前存储仍等于发起时的旧密码时写入新密码，避免用户中途退出后被迟到响应恢复凭据；
 * 3. 若改密请求本身失败（如服务端密码已被修改导致 401），解除暂缓后按常规 401 流程处理。
 */
export async function runAdminPasswordUpdate<T extends { success?: boolean }>(
  authStorage: WritableAuthStorage,
  controller: Pick<UnauthorizedController, 'beginKeyRotation' | 'reset' | 'handleError'>,
  nextPassword: string | undefined,
  request: () => Promise<T>,
): Promise<T> {
  const previousKey = nextPassword ? authStorage.getApiKey() : null
  const finishRotation = previousKey ? controller.beginKeyRotation(previousKey) : null
  try {
    const data = await request()
    if (data?.success && nextPassword && previousKey && authStorage.getApiKey() === previousKey) {
      authStorage.setApiKey(nextPassword)
      controller.reset()
    }
    return data
  } catch (error) {
    if (finishRotation) {
      finishRotation()
      controller.handleError(error)
    }
    throw error
  } finally {
    finishRotation?.()
  }
}

export type StoredSessionResult =
  | { status: 'authenticated' }
  | { status: 'invalid' }
  | { status: 'unauthenticated' }
  /** 管理密码被连续输错锁定：保留缓存、停留在登录页并展示倒计时 */
  | { status: 'locked'; seconds: number | null }

/**
 * 启动期校验本地保存的管理员密码：
 * - 校验通过 → 进入主面板
 * - 返回 401 且当前存储仍为该密码 → 清除失效缓存，停留在登录页并提示
 * - 返回 429（管理密码连续输错锁定）→ 保留缓存，停留在登录页并展示锁定倒计时
 * - 校验期间另一标签页已更新或清空密码 → 改为按最新凭据重新判断，避免旧结果误删新密码
 * - 网络异常 / 5xx（如冷启动或后端临时不可达）→ 保留缓存并进入主面板，交给页面重试按钮处理
 */
export async function checkStoredAdminSession(
  authStorage: AuthStorage,
  verify: (apiKey: string) => Promise<void>,
): Promise<StoredSessionResult> {
  for (let attempt = 0; attempt < MAX_SESSION_CHECK_ATTEMPTS; attempt += 1) {
    const savedKey = authStorage.getApiKey()
    if (!savedKey) return { status: 'unauthenticated' }

    try {
      await verify(savedKey)
      const latestKey = authStorage.getApiKey()
      if (!latestKey) return { status: 'unauthenticated' }
      if (latestKey !== savedKey) continue
      return { status: 'authenticated' }
    } catch (error) {
      const latestKey = authStorage.getApiKey()
      if (!latestKey) return { status: 'unauthenticated' }
      if (latestKey !== savedKey) continue

      if (isUnauthorizedError(error)) {
        authStorage.removeApiKey()
        return { status: 'invalid' }
      }
      if (isRateLimitedError(error)) {
        return { status: 'locked', seconds: retryAfterSeconds(error) }
      }
      return { status: 'authenticated' }
    }
  }

  return { status: authStorage.getApiKey() ? 'authenticated' : 'unauthenticated' }
}
