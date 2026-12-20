// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === '@/lib/account-state') {
      return { url: 'data:text/javascript,export const ACCOUNT_STATE_VISUAL = {}', shortCircuit: true }
    }
    if (specifier === '@/types/codex') {
      return { url: 'data:text/javascript,export {}', shortCircuit: true }
    }
    return nextResolve(specifier, context)
  },
})

const { describeCodexSubscription, formatSubscriptionDate } = await import('../src/lib/codex.ts')
const zh = JSON.parse(readFileSync(new URL('../src/i18n/locales/zh.json', import.meta.url), 'utf8'))
const en = JSON.parse(readFileSync(new URL('../src/i18n/locales/en.json', import.meta.url), 'utf8'))

test('续费日期按北京时间格式化为 YYYY-MM-DD', () => {
  assert.equal(formatSubscriptionDate('2027-01-08T16:00:00Z'), '2027-01-09')
  assert.equal(formatSubscriptionDate('2027-01-09T00:00:00Z'), '2027-01-09')
  assert.equal(formatSubscriptionDate('bad'), null)
  assert.equal(formatSubscriptionDate(null), null)
})

test('续费徽标按剩余天数分档：≤3 天红、≤9 天黄、其余绿，过期红', () => {
  const now = Date.parse('2026-12-20T00:00:00Z')
  assert.equal(describeCodexSubscription('2027-01-09T00:00:00Z', now)?.tone, 'ok')
  assert.equal(describeCodexSubscription('2026-12-28T00:00:00Z', now)?.tone, 'warn')
  assert.equal(describeCodexSubscription('2026-12-22T00:00:00Z', now)?.tone, 'danger')
  assert.equal(describeCodexSubscription('2026-12-19T00:00:00Z', now)?.tone, 'danger')
  assert.equal(describeCodexSubscription(null, now), null)
  assert.equal(describeCodexSubscription('bad', now), null)
})

test('codex 订阅与重置徽标 i18n 键在中英文对齐', () => {
  for (const key of ['subscriptionRenews', 'resetCreditsBadge']) {
    assert.equal(typeof zh.codex[key], 'string')
    assert.equal(typeof en.codex[key], 'string')
    assert.ok(zh.codex[key].trim().length > 0)
    assert.ok(en.codex[key].trim().length > 0)
  }
})
