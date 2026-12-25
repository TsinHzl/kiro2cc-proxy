// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === '@/types/codex') {
      return { url: 'data:text/javascript,export {}', shortCircuit: true }
    }
    return nextResolve(specifier, context)
  },
})

const { sortResetCredits, isExpiringSoon, formatCreditExpiry, formatResetTime } = await import(
  '../src/lib/codex-reset-credits.ts'
)

const zh = JSON.parse(readFileSync(new URL('../src/i18n/locales/zh.json', import.meta.url), 'utf8'))
const en = JSON.parse(readFileSync(new URL('../src/i18n/locales/en.json', import.meta.url), 'utf8'))

test('重置券按过期时间升序，丢弃无效时间并保留稳定 key', () => {
  const sorted = sortResetCredits([
    { id: 'b', grantedAt: '2026-12-02T00:00:00Z', expiresAt: '2026-12-20T00:00:00Z' },
    { id: 'a', grantedAt: '2026-12-01T00:00:00Z', expiresAt: '2026-12-30T00:00:00Z' },
    { id: '', grantedAt: '', expiresAt: 'not-a-date' },
  ])
  assert.deepEqual(sorted.map((s) => s.key), ['b', 'a'])
  assert.ok(sorted[0].expiresAtMs < sorted[1].expiresAtMs)
  assert.deepEqual(sortResetCredits(null), [])
})

test('7 天内到期才高亮', () => {
  const now = Date.parse('2026-12-19T00:00:00Z')
  assert.equal(isExpiringSoon(now + 6 * 86400_000, now), true)
  assert.equal(isExpiringSoon(now + 8 * 86400_000, now), false)
})

test('过期时间按 UTC+8 格式化为 YYYY-MM-DD HH:mm:ss', () => {
  assert.equal(formatCreditExpiry('2026-12-26T05:59:41Z'), '2026-12-26 13:59:41')
  assert.equal(formatCreditExpiry('bad'), '—')
})

test('下次重置时间按北京时间格式化，过期、缺失或无效返回 null', () => {
  const now = Date.parse('2026-12-25T00:00:00Z')
  assert.equal(formatResetTime('2026-12-26T05:59:41Z', now), '2026-12-26 13:59:41')
  assert.equal(formatResetTime('2026-12-25T00:00:00Z', now), null)
  assert.equal(formatResetTime('bad', now), null)
  assert.equal(formatResetTime(null, now), null)
})

test('codexResetCredits i18n 文案在中英文词典中键对齐且非空', () => {
  const zhKeys = Object.keys(zh.codexResetCredits ?? {}).sort()
  const enKeys = Object.keys(en.codexResetCredits ?? {}).sort()
  assert.deepEqual(zhKeys, enKeys)
  assert.ok(zhKeys.length > 0)
  for (const key of zhKeys) {
    assert.equal(typeof zh.codexResetCredits[key], 'string')
    assert.ok(zh.codexResetCredits[key].trim().length > 0, `empty zh.codexResetCredits.${key}`)
    assert.equal(typeof en.codexResetCredits[key], 'string')
    assert.ok(en.codexResetCredits[key].trim().length > 0, `empty en.codexResetCredits.${key}`)
  }
})
