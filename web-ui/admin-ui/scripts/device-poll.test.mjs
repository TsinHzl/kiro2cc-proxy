// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'

const { nextDelay, shouldStop, resolveExpiresAtMs } = await import('../src/lib/device-poll.ts')

test('nextDelay 正常模式保持后端间隔', () => {
  assert.equal(nextDelay(5, false), 5)
  assert.equal(nextDelay(12, false), 12)
})

test('nextDelay slowDown 只保下限（增量由后端负责）', () => {
  // 后端已把 interval +5 并返回，前端不再叠加
  assert.equal(nextDelay(5, true), 10)
  assert.equal(nextDelay(8, true), 10)
  assert.equal(nextDelay(15, true), 15)
})

test('nextDelay slowDown 有 10 秒下限', () => {
  // 2 + 5 = 7 < 10 → 取 10
  assert.equal(nextDelay(2, true), 10)
})

test('nextDelay 非法间隔回退到 5 秒', () => {
  assert.equal(nextDelay(0, false), 5)
  assert.equal(nextDelay(-1, false), 5)
  assert.equal(nextDelay(Number.NaN, false), 5)
  assert.equal(nextDelay(0, true), 10)
})

test('shouldStop 到达或超过到期时间为 true', () => {
  assert.equal(shouldStop(1000, 1000), true)
  assert.equal(shouldStop(1001, 1000), true)
  assert.equal(shouldStop(999, 1000), false)
})

test('resolveExpiresAtMs 把剩余秒数换算为绝对时间戳', () => {
  assert.equal(resolveExpiresAtMs('600', 1000), 1000 + 600_000)
  assert.equal(resolveExpiresAtMs(60, 0), 60_000)
})

test('resolveExpiresAtMs 对非法值回退到 10 分钟', () => {
  const now = 5000
  // 非数字、NaN、负数、零、Infinity 都回退
  for (const bad of ['10m', Number.NaN, -1, 0, Number.POSITIVE_INFINITY]) {
    assert.equal(resolveExpiresAtMs(bad, now), now + 600_000)
  }
})

test('resolveExpiresAtMs 对换算后溢出的超大值回退', () => {
  // 1e308 是有限值，但 ×1000 溢出为 Infinity
  assert.equal(resolveExpiresAtMs(1e308, 0), 600_000)
})
