import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import test from 'node:test'

// 状态判定不依赖排序用的浏览器语言环境。
registerHooks({
  resolve(specifier, context, nextResolve) {
    return nextResolve(specifier === '@/lib/locale'
      ? 'data:text/javascript,export function localeTag(){return "zh-CN"}'
      : specifier, context)
  },
})
const {
  deriveAccountState: derive, accountStateGroup, crossedAccountExpiry,
  accountStatusTargets, batchSetDisabled, remainingSelection,
} = await import('../src/lib/account-state.ts')
const now = Date.parse('2026-12-14T12:00:00+08:00')
const item = {
  id: 3, disabled: false, healthStatus: 'healthy', successCount: 488,
  expiresAt: '2026-12-12T21:51:07+08:00',
}

test('查询失败优先于到期、历史成功和旧余额，恢复后按最新到期时间判断', () => {
  const renewed = { ...item, expiresAt: new Date(now + 1000).toISOString() }
  assert.equal(derive(item, false, true, now), 'query_error')
  assert.equal(derive(renewed, true, true, now), 'query_error')
  assert.equal(derive(item, true, false, now), 'refresh_pending')
  assert.equal(derive(renewed, true, false, now), 'healthy')
  assert.equal(derive(renewed, true, false, now + 1000), 'refresh_pending')
  assert.equal(accountStateGroup('query_error'), 'abnormal')
  assert.equal(accountStateGroup('refresh_pending'), 'pending')
})

test('只有明确撤销显示登录失效，查询失败不覆盖禁用原因', () => {
  for (const [disabledReason, expected] of [
    ['invalid_refresh_token', 'login_expired'], ['manual', 'disabled'],
    ['too_many_refresh_failures', 'disabled'], ['quota_exceeded', 'quota_exceeded'],
    ['quota_limit_reached', 'quota_limit_reached'],
  ]) {
    assert.equal(derive({ ...item, disabled: true, disabledReason }, false, true, now), expected)
  }
  assert.equal(accountStateGroup('login_expired'), 'disabled')
})

test('缺失或无效时间不推断过期，已有告警和异常不被待刷新覆盖', () => {
  for (const expiresAt of [null, 'invalid']) {
    assert.equal(derive({ ...item, expiresAt }, false, false, now), 'healthy')
    assert.equal(derive({ ...item, expiresAt, successCount: 0 }, false, false, now), 'pending')
  }
  assert.equal(derive({ ...item, healthStatus: 'warning' }, true, false, now), 'warning')
  assert.equal(derive({ ...item, healthStatus: 'warning' }, true, true, now), 'query_error')
  assert.equal(derive({ ...item, healthStatus: 'degraded' }, true, true, now), 'error')
})

test('原有筛选分组保持不变，告警与异常仍合并', () => {
  for (const state of ['quota_exceeded', 'quota_limit_reached', 'disabled', 'healthy', 'pending']) {
    assert.equal(accountStateGroup(state), state)
  }
  assert.equal(accountStateGroup('warning'), 'abnormal')
  assert.equal(accountStateGroup('error'), 'abnormal')
})

test('多个账号在同一心跳到期只需同步一次，下次心跳不重复触发', () => {
  const at = ms => ({ ...item, expiresAt: new Date(now + ms).toISOString() })
  const rows = [at(5000), { ...at(30000), id: 4 }]
  assert.equal(crossedAccountExpiry(rows, now, now + 30000), true)
  assert.equal(crossedAccountExpiry(rows, now + 30000, now + 60000), false)
  assert.equal(crossedAccountExpiry([at(30000)], now, now + 30000), true)
  assert.equal(crossedAccountExpiry([
    at(0), at(30001), { ...at(1), disabled: true },
    { ...item, expiresAt: null }, { ...item, expiresAt: 'invalid' },
  ], now, now + 30000), false)
})

test('批量启停按跨页勾选和当前状态分组，跳过已删除和未勾选账号', () => {
  const rows = [
    item,
    { ...item, id: 51, disabled: true, disabledReason: 'quota_exceeded' },
    { ...item, id: 52, disabled: true, disabledReason: 'manual' },
    { ...item, id: 53 },
  ]
  assert.deepEqual(accountStatusTargets(rows, new Set([3, 51, 52, 99])), {
    enable: [51, 52], disable: [3],
  })
  assert.deepEqual(accountStatusTargets(rows, new Set([99])), { enable: [], disable: [] })
})

test('批量启用逐个等待，失败后继续，保留失败账号和原因', async () => {
  const events = []
  const error = new Error('低于保留底线')
  const result = await batchSetDisabled([3, 51, 52], false, async (id, disabled) => {
    events.push([id, disabled])
    await Promise.resolve()
    events.push(id)
    if (id === 51) throw error
    return id !== 52
  }, () => true)
  assert.deepEqual(events, [[3, false], 3, [51, false], 51, [52, false], 52])
  assert.deepEqual(result, { failed: new Map([[51, error]]), skipped: 1 })
})

test('批量禁用只处理仍启用的账号，全部成功时没有失败项', async () => {
  const rows = [item, { ...item, id: 51, disabled: true, disabledReason: 'quota_limit_reached' }]
  const { disable } = accountStatusTargets(rows, new Set([3, 51]))
  const requests = []
  const result = await batchSetDisabled(disable, true, async (id, disabled) => {
    requests.push([id, disabled])
    return true
  }, () => true)
  assert.deepEqual(requests, [[3, true]])
  assert.deepEqual(result, { failed: new Map(), skipped: 0 })
})

test('会话结束或鉴权失效时停止派发，旧批次不返回完成统计', async () => {
  for (const reason of ['logout', 401, 429]) {
    let active = true
    const sent = []
    const result = await batchSetDisabled([1, 2], true, async id => {
      sent.push(id)
      if (reason !== 'logout') throw { response: { status: reason } }
      active = false
      return true
    }, () => active)
    assert.deepEqual(sent, [1])
    assert.equal(result, undefined)
  }
})

test('清理成功和跳过项，保留失败、重新勾选、未参与及新增项', () => {
  const current = new Set([1, 2, 3, 4, 5, 6])
  const pending = new Set([1, 2, 3, 4])
  pending.delete(3)
  const failed = new Map([[2, new Error()]])
  assert.deepEqual(remainingSelection(current, pending, failed), new Set([2, 3, 5, 6]))
  assert.equal(current.size, 6)
})
