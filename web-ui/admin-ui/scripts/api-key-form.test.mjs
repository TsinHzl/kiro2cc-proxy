// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

const {
  computeEditedExpiryPreview,
  filterCredentialsForPicker,
  formatMaskedApiKey,
  getInitialEditDuration,
  getRemainingBreakdown,
  parsePositiveQuota,
  sanitizeDurationInput,
  sanitizeQuotaInput,
  toDurationDays,
} = await import('../src/lib/api-key-form.ts')

const zh = JSON.parse(readFileSync(new URL('../src/i18n/locales/zh.json', import.meta.url), 'utf8'))
const en = JSON.parse(readFileSync(new URL('../src/i18n/locales/en.json', import.meta.url), 'utf8'))

function baseKey(overrides = {}) {
  return {
    id: 1,
    key: 'sk-1234567890abcdef1234567890abcdef',
    name: 'Test Key',
    enabled: true,
    createdAt: '2026-12-01T00:00:00Z',
    expiresAt: null,
    spendingLimit: null,
    limitUnit: 'usd',
    durationDays: null,
    activatedAt: null,
    boundCredentialIds: [],
    ...overrides,
  }
}

test('toDurationDays 与 sanitizeDurationInput / sanitizeQuotaInput 边界正确', () => {
  assert.equal(toDurationDays(12, 'hours'), 0.5)
  assert.equal(toDurationDays(3, 'days'), 3)

  assert.equal(sanitizeDurationInput(''), '')
  assert.equal(sanitizeDurationInput('0'), '')
  assert.equal(sanitizeDurationInput('abc14d'), 14)

  assert.equal(sanitizeQuotaInput('12.50'), '12.50')
  assert.equal(sanitizeQuotaInput('12.3.4'), '12.34')
  assert.equal(sanitizeQuotaInput('$100abc'), '100')

  assert.equal(parsePositiveQuota(''), null)
  assert.equal(parsePositiveQuota('0'), null)
  assert.equal(parsePositiveQuota('12.5'), 12.5)
})

test('formatMaskedApiKey 掩码与 getRemainingBreakdown 剩余时间计算准确', () => {
  assert.equal(formatMaskedApiKey('sk-1234567890abcdef'), 'sk-1234...cdef')
  assert.equal(formatMaskedApiKey('short-key'), 'short-key')

  const nowMs = Date.parse('2026-12-08T00:00:00Z')
  assert.deepEqual(getRemainingBreakdown('2026-12-10T03:30:00Z', nowMs), {
    expired: false,
    days: 2,
    hours: 3,
    minutes: 30,
  })
  assert.deepEqual(getRemainingBreakdown('2026-12-07T23:59:00Z', nowMs), {
    expired: true,
    days: 0,
    hours: 0,
    minutes: 0,
  })
})

test('getInitialEditDuration 按 Key 状态避免误高亮续期档位', () => {
  // 待激活（12 小时）：回显当前待激活配置
  assert.deepEqual(
    getInitialEditDuration(baseKey({ durationDays: 0.5, activatedAt: null })),
    { duration: 12, unit: 'hours' },
  )
  // 永不过期：回显 null
  assert.deepEqual(getInitialEditDuration(baseKey()), { duration: null, unit: 'days' })
  // 按额度 Key：回显 null（切到按日期时默认为永不过期）
  assert.deepEqual(
    getInitialEditDuration(baseKey({ spendingLimit: 100 })),
    { duration: null, unit: 'days' },
  )
  // 已激活带过期时间：不预选任何续期档位
  assert.deepEqual(
    getInitialEditDuration(
      baseKey({
        durationDays: 7,
        activatedAt: '2026-12-01T00:00:00Z',
        expiresAt: '2026-12-08T00:00:00Z',
      }),
    ),
    { duration: '', unit: 'days' },
  )
})

test('computeEditedExpiryPreview 语义与后端 ApiKeyManager::update 对齐', () => {
  const nowMs = Date.parse('2026-12-08T00:00:00Z')

  // 活跃带过期 Key：未改保持不变，改了从原 expiresAt 增量续期
  const activeKey = baseKey({
    durationDays: 7,
    activatedAt: '2026-12-02T00:00:00Z',
    expiresAt: '2026-12-09T00:00:00Z',
  })
  assert.equal(computeEditedExpiryPreview(activeKey, '', 'days', false, nowMs).kind, 'unchanged_expiry')
  assert.deepEqual(computeEditedExpiryPreview(activeKey, 3, 'days', true, nowMs), {
    kind: 'extend_existing',
    targetDateMs: Date.parse('2026-12-12T00:00:00Z'),
  })

  // 永不过期 Key 设置时长：从 now 起立即激活
  const neverKey = baseKey()
  assert.deepEqual(computeEditedExpiryPreview(neverKey, 1, 'days', true, nowMs), {
    kind: 'activate_now',
    targetDateMs: Date.parse('2026-12-09T00:00:00Z'),
  })

  // 已过期且启用 Key 设置时长：后端清空 expiresAt 后从 now 立即激活
  const expiredKey = baseKey({
    durationDays: 1,
    activatedAt: '2026-12-01T00:00:00Z',
    expiresAt: '2026-12-02T00:00:00Z',
  })
  assert.equal(computeEditedExpiryPreview(expiredKey, '', 'days', false, nowMs).kind, 'unchanged_expired')
  assert.deepEqual(computeEditedExpiryPreview(expiredKey, 6, 'hours', true, nowMs), {
    kind: 'activate_now',
    targetDateMs: Date.parse('2026-12-08T06:00:00Z'),
  })

  // 待激活 / 已停用 Key：重置为懒激活
  const pendingKey = baseKey({ durationDays: 1, activatedAt: null })
  assert.deepEqual(computeEditedExpiryPreview(pendingKey, 3, 'days', true, nowMs), {
    kind: 'pending_lazy',
    value: 3,
    unit: 'days',
  })
  const disabledKey = baseKey({ enabled: false, activatedAt: '2026-12-01T00:00:00Z' })
  assert.deepEqual(computeEditedExpiryPreview(disabledKey, 2, 'days', true, nowMs), {
    kind: 'pending_lazy',
    value: 2,
    unit: 'days',
  })

  // 清空输入时返回 invalid，设为 null 时返回 never
  assert.equal(computeEditedExpiryPreview(activeKey, '', 'days', true, nowMs).kind, 'invalid')
  assert.equal(computeEditedExpiryPreview(activeKey, null, 'days', true, nowMs).kind, 'never')
})

test('filterCredentialsForPicker 支持按昵称、邮箱和 #编号搜索', () => {
  const creds = [
    { id: 1, email: 'alice@example.com', nickname: '主力号' },
    { id: 2, email: 'bob@example.com', nickname: 'Backup' },
    { id: 15, email: 'charlie@example.com' },
  ]
  assert.deepEqual(
    filterCredentialsForPicker(creds, '主力').map((c) => c.id),
    [1],
  )
  assert.deepEqual(
    filterCredentialsForPicker(creds, 'BOB').map((c) => c.id),
    [2],
  )
  assert.deepEqual(
    filterCredentialsForPicker(creds, '#15').map((c) => c.id),
    [15],
  )
})

test('apiKeys i18n 文案在中英文词典中保持键对齐且非空', () => {
  const zhKeys = Object.keys(zh.apiKeys ?? {}).sort()
  const enKeys = Object.keys(en.apiKeys ?? {}).sort()
  assert.deepEqual(zhKeys, enKeys)
  for (const key of zhKeys) {
    assert.equal(typeof zh.apiKeys[key], 'string')
    assert.ok(zh.apiKeys[key].trim().length > 0, `empty zh.apiKeys.${key}`)
    assert.equal(typeof en.apiKeys[key], 'string')
    assert.ok(en.apiKeys[key].trim().length > 0, `empty en.apiKeys.${key}`)
  }
})
