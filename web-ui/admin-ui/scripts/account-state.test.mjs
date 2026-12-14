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
const { deriveAccountState: derive, accountStateGroup } = await import('../src/lib/account-state.ts')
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
  assert.equal(derive({ ...item, healthStatus: 'degraded' }, true, true, now), 'error')
})
