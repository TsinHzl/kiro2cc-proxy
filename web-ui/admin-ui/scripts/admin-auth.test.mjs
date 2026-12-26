// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'

const {
  isUnauthorizedError,
  isRateLimitedError,
  retryAfterSeconds,
  extractSentApiKey,
  createUnauthorizedController,
  runAdminPasswordUpdate,
  checkStoredAdminSession,
} = await import('../src/lib/admin-auth.ts')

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

test('生图队列满不退出登录，管理密码锁定仍通知登录页', () => {
  const controller = createUnauthorizedController(createMemoryStorage('test'))
  const notices = []
  controller.registerRateLimited(seconds => notices.push(seconds))
  const error = type => ({
    config: { headers: { 'x-api-key': 'test' } },
    response: { status: 429, data: { error: { type } }, headers: { 'retry-after': '60' } },
  })
  assert.equal(controller.handleRateLimited(error('image_queue_full')), false)
  assert.deepEqual(notices, [])
  assert.equal(controller.handleRateLimited(error('rate_limit_error')), true)
  assert.deepEqual(notices, [60])
})

test('isRateLimitedError 与 retryAfterSeconds 识别 429 锁定响应', () => {
  assert.equal(isRateLimitedError({ response: { status: 429 } }), true)
  assert.equal(isRateLimitedError({ status: 429 }), true)
  assert.equal(isRateLimitedError({ response: { status: 401 } }), false)
  assert.equal(isRateLimitedError(null), false)

  assert.equal(
    retryAfterSeconds({ response: { headers: { 'Retry-After': '600' } } }),
    600,
  )
  assert.equal(
    retryAfterSeconds({
      response: { headers: { get: (name) => (name === 'retry-after' ? '42' : null) } },
    }),
    42,
  )
  assert.equal(retryAfterSeconds({ response: { headers: {} } }), null)
  assert.equal(retryAfterSeconds({ response: { headers: { 'retry-after': '0' } } }), null)
  assert.equal(retryAfterSeconds({ response: { headers: { 'retry-after': 'abc' } } }), null)
  // 非纯数字前缀 / 小数 / 超大数值一律视为非法
  assert.equal(retryAfterSeconds({ response: { headers: { 'retry-after': '30s' } } }), null)
  assert.equal(retryAfterSeconds({ response: { headers: { 'retry-after': '1.5' } } }), null)
  assert.equal(
    retryAfterSeconds({ response: { headers: { 'retry-after': '99999999999999999999' } } }),
    null,
  )
  // 超上限钳制到 1 天
  assert.equal(
    retryAfterSeconds({ response: { headers: { 'retry-after': '999999' } } }),
    86_400,
  )
  assert.equal(retryAfterSeconds(null), null)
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

test('未去重重置前重复通知不会静默清缓存；reset 后重新登录同密码可再次触发退登', () => {
  const storage = createMemoryStorage('sk-same')
  const controller = createUnauthorizedController(storage)
  let logoutCalls = 0
  controller.register(() => { logoutCalls += 1 })

  const err401 = { response: { status: 401 }, config: { headers: { 'x-api-key': 'sk-same' } } }
  assert.equal(controller.handleError(err401), true)
  assert.equal(storage.getApiKey(), null)
  assert.equal(logoutCalls, 1)

  // 未 reset 时即便存储重新出现同 key，去重拦截也不应静默删除存储
  storage.setApiKey('sk-same')
  assert.equal(controller.handleError(err401), false)
  assert.equal(storage.getApiKey(), 'sk-same')
  assert.equal(logoutCalls, 1)

  // 重新登录调用 reset() 后，若再次 401 应正常退登
  controller.reset()
  assert.equal(controller.handleError(err401), true)
  assert.equal(storage.getApiKey(), null)
  assert.equal(logoutCalls, 2)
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

test('缺失 x-api-key 请求头的迟到 401 不会误踢当前已登录会话', () => {
  const storage = createMemoryStorage('sk-new')
  const controller = createUnauthorizedController(storage)
  let logoutCalls = 0
  controller.register(() => { logoutCalls += 1 })

  const headerless401 = { response: { status: 401 }, config: { headers: {} } }
  assert.equal(controller.handleError(headerless401), false)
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

test('runAdminPasswordUpdate 改密期间暂缓并发旧密码 401，成功后同步新密码', async () => {
  const storage = createMemoryStorage('sk-old')
  const controller = createUnauthorizedController(storage)
  let logoutCalls = 0
  controller.register(() => { logoutCalls += 1 })

  const old401 = { response: { status: 401 }, config: { headers: { 'x-api-key': 'sk-old' } } }
  let resolvePut
  const putPromise = runAdminPasswordUpdate(storage, controller, 'sk-new', () =>
    new Promise((resolve) => { resolvePut = resolve })
  )

  // 服务端先更新密码后，后台轮询携带旧密码返回 401 不应误退登
  assert.equal(controller.handleError(old401), false)
  assert.equal(storage.getApiKey(), 'sk-old')
  assert.equal(logoutCalls, 0)

  resolvePut({ success: true, message: 'ok' })
  const result = await putPromise
  assert.equal(result.success, true)
  assert.equal(storage.getApiKey(), 'sk-new')
  assert.equal(logoutCalls, 0)

  // 改密完成后迟到的旧密码 401 仍被忽略；新密码 401 正常触发退登
  assert.equal(controller.handleError(old401), false)
  assert.equal(storage.getApiKey(), 'sk-new')
  const new401 = { response: { status: 401 }, config: { headers: { 'x-api-key': 'sk-new' } } }
  assert.equal(controller.handleError(new401), true)
  assert.equal(storage.getApiKey(), null)
  assert.equal(logoutCalls, 1)
})

test('runAdminPasswordUpdate 在用户中途退出后，迟到的成功响应不会写回新密码', async () => {
  const storage = createMemoryStorage('sk-old')
  const controller = createUnauthorizedController(storage)

  let resolvePut
  const putPromise = runAdminPasswordUpdate(storage, controller, 'sk-new', () =>
    new Promise((resolve) => { resolvePut = resolve })
  )

  // 模拟用户在改密请求在途期间主动点击退出
  storage.removeApiKey()

  resolvePut({ success: true, message: 'ok' })
  await putPromise
  assert.equal(storage.getApiKey(), null)
})

test('runAdminPasswordUpdate 自身返回 401 时解除暂缓并正常触发退登', async () => {
  const storage = createMemoryStorage('sk-old')
  const controller = createUnauthorizedController(storage)
  let logoutCalls = 0
  controller.register(() => { logoutCalls += 1 })

  const put401 = { response: { status: 401 }, config: { headers: { 'x-api-key': 'sk-old' } } }
  await assert.rejects(
    () => runAdminPasswordUpdate(storage, controller, 'sk-new', async () => {
      // 模拟 Axios 拦截器先收到 401（此时处于暂缓期）
      assert.equal(controller.handleError(put401), false)
      throw put401
    }),
    (err) => err === put401,
  )

  assert.equal(storage.getApiKey(), null)
  assert.equal(logoutCalls, 1)
})

test('runAdminPasswordUpdate 返回非 401 错误后释放暂缓且保留原密码', async () => {
  const storage = createMemoryStorage('sk-old')
  const controller = createUnauthorizedController(storage)
  let logoutCalls = 0
  controller.register(() => { logoutCalls += 1 })

  const err500 = { response: { status: 500 }, config: { headers: { 'x-api-key': 'sk-old' } } }
  await assert.rejects(
    () => runAdminPasswordUpdate(storage, controller, 'sk-new', async () => { throw err500 }),
    (err) => err === err500,
  )

  assert.equal(storage.getApiKey(), 'sk-old')
  assert.equal(logoutCalls, 0)

  // 暂缓已释放，后续真实的 401 应正常触发退登
  const old401 = { response: { status: 401 }, config: { headers: { 'x-api-key': 'sk-old' } } }
  assert.equal(controller.handleError(old401), true)
  assert.equal(storage.getApiKey(), null)
  assert.equal(logoutCalls, 1)
})

test('checkStoredAdminSession 在启动期区分有效、401 失效与临时故障', async () => {
  const emptyStorage = createMemoryStorage(null)
  assert.deepEqual(
    await checkStoredAdminSession(emptyStorage, async () => {}),
    { status: 'unauthenticated' },
  )

  const okStorage = createMemoryStorage('sk-good')
  assert.deepEqual(
    await checkStoredAdminSession(okStorage, async () => {}),
    { status: 'authenticated' },
  )
  assert.equal(okStorage.getApiKey(), 'sk-good')

  const badStorage = createMemoryStorage('sk-expired')
  assert.deepEqual(
    await checkStoredAdminSession(badStorage, async () => {
      throw { response: { status: 401 } }
    }),
    { status: 'invalid' },
  )
  assert.equal(badStorage.getApiKey(), null)

  // 冷启动 503 / 网络超时不应误删有效密码
  const transientStorage = createMemoryStorage('sk-good')
  assert.deepEqual(
    await checkStoredAdminSession(transientStorage, async () => {
      throw { response: { status: 503 } }
    }),
    { status: 'authenticated' },
  )
  assert.equal(transientStorage.getApiKey(), 'sk-good')

  // 管理密码连续输错锁定（429）：保留本地密码并返回 locked + 剩余秒数
  const lockedStorage = createMemoryStorage('sk-good')
  assert.deepEqual(
    await checkStoredAdminSession(lockedStorage, async () => {
      throw { response: { status: 429, headers: { 'retry-after': '120' } } }
    }),
    { status: 'locked', seconds: 120 },
  )
  assert.equal(lockedStorage.getApiKey(), 'sk-good')
})

test('checkStoredAdminSession 校验期间若另一标签页更新或清空密码，不误删新凭据并重验最新值', async () => {
  // 场景 1：旧密码校验返回 401 前，另一标签页已写入新有效密码 → 不删新密码，并改验新密码通过
  const rotatedStorage = createMemoryStorage('sk-old')
  const verifiedKeys = []
  const rotatedResult = await checkStoredAdminSession(rotatedStorage, async (key) => {
    verifiedKeys.push(key)
    if (key === 'sk-old') {
      rotatedStorage.setApiKey('sk-new')
      throw { response: { status: 401 } }
    }
  })
  assert.deepEqual(rotatedResult, { status: 'authenticated' })
  assert.deepEqual(verifiedKeys, ['sk-old', 'sk-new'])
  assert.equal(rotatedStorage.getApiKey(), 'sk-new')

  // 场景 2：校验期间另一标签页已退出清空存储 → 返回 unauthenticated
  const clearedStorage = createMemoryStorage('sk-old')
  const clearedResult = await checkStoredAdminSession(clearedStorage, async () => {
    clearedStorage.removeApiKey()
    throw { response: { status: 401 } }
  })
  assert.deepEqual(clearedResult, { status: 'unauthenticated' })
  assert.equal(clearedStorage.getApiKey(), null)
})
