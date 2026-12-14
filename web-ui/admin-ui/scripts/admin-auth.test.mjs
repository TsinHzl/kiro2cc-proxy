// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import ts from 'typescript'

const source = readFileSync(new URL('../src/lib/admin-auth.ts', import.meta.url), 'utf8')
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
})

const mod = { exports: {} }
new Function('exports', 'module', outputText)(mod.exports, mod)
const {
  isUnauthorizedError,
  extractSentApiKey,
  createUnauthorizedController,
  checkStoredAdminSession,
} = mod.exports

function createMemoryStorage(initial = null) {
  let value = initial
  return {
    getApiKey: () => value,
    setApiKey: (next) => { value = next },
    removeApiKey: () => { value = null },
  }
}

test('isUnauthorizedError 仅识别 HTTP 401 错误', () => {
  assert.equal(isUnauthorizedError({ response: { status: 401 } }), true)
  assert.equal(isUnauthorizedError({ status: 401 }), true)
  assert.equal(isUnauthorizedError({ response: { status: 500 } }), false)
  assert.equal(isUnauthorizedError({ response: { status: 403 } }), false)
  assert.equal(isUnauthorizedError(new Error('Network Error')), false)
  assert.equal(isUnauthorizedError(null), false)
})

test('extractSentApiKey 兼容普通 headers 对象与 AxiosHeaders.get()', () => {
  assert.equal(
    extractSentApiKey({ config: { headers: { 'x-api-key': 'sk-old' } } }),
    'sk-old',
  )
  assert.equal(
    extractSentApiKey({ config: { headers: { 'X-Api-Key': 'sk-upper' } } }),
    'sk-upper',
  )
  assert.equal(
    extractSentApiKey({
      config: {
        headers: {
          get: (name) => (name === 'x-api-key' ? 'sk-axios' : undefined),
        },
      },
    }),
    'sk-axios',
  )
  assert.equal(extractSentApiKey({ config: {} }), null)
})

test('401 响应清除本地缓存并只触发一次退登回调', () => {
  const storage = createMemoryStorage('sk-bad')
  const controller = createUnauthorizedController(storage)
  let logoutCalls = 0
  controller.register(() => { logoutCalls += 1 })

  const err401 = { response: { status: 401 }, config: { headers: { 'x-api-key': 'sk-bad' } } }
  assert.equal(controller.handleError(err401), true)
  assert.equal(storage.getApiKey(), null)
  assert.equal(logoutCalls, 1)

  // 并发到达的第二条 401 不应重复触发退登
  assert.equal(controller.handleError(err401), false)
  assert.equal(logoutCalls, 1)
})

test('旧密码请求迟到的 401 不会误踢已更新为新密码的会话', () => {
  const storage = createMemoryStorage('sk-new')
  const controller = createUnauthorizedController(storage)
  let logoutCalls = 0
  controller.register(() => { logoutCalls += 1 })

  const stale401 = { response: { status: 401 }, config: { headers: { 'x-api-key': 'sk-old' } } }
  assert.equal(controller.handleError(stale401), false)
  assert.equal(storage.getApiKey(), 'sk-new')
  assert.equal(logoutCalls, 0)
})

test('非 401 错误不会清除本地密码或触发退登', () => {
  const storage = createMemoryStorage('sk-valid')
  const controller = createUnauthorizedController(storage)
  let logoutCalls = 0
  controller.register(() => { logoutCalls += 1 })

  assert.equal(controller.handleError({ response: { status: 503 } }), false)
  assert.equal(controller.handleError(new Error('timeout')), false)
  assert.equal(storage.getApiKey(), 'sk-valid')
  assert.equal(logoutCalls, 0)
})

test('checkStoredAdminSession 在启动期区分有效、401 失效与临时故障', async () => {
  const emptyStorage = createMemoryStorage(null)
  assert.equal(
    await checkStoredAdminSession(emptyStorage, async () => {}),
    'unauthenticated',
  )

  const okStorage = createMemoryStorage('sk-good')
  assert.equal(
    await checkStoredAdminSession(okStorage, async () => {}),
    'authenticated',
  )
  assert.equal(okStorage.getApiKey(), 'sk-good')

  const badStorage = createMemoryStorage('sk-expired')
  assert.equal(
    await checkStoredAdminSession(badStorage, async () => {
      throw { response: { status: 401 } }
    }),
    'invalid',
  )
  assert.equal(badStorage.getApiKey(), null)

  // 冷启动 503 / 网络超时不应误删有效密码
  const transientStorage = createMemoryStorage('sk-good')
  assert.equal(
    await checkStoredAdminSession(transientStorage, async () => {
      throw { response: { status: 503 } }
    }),
    'authenticated',
  )
  assert.equal(transientStorage.getApiKey(), 'sk-good')
})
