// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === '@/types/api') {
      return { url: 'data:text/javascript,export {}', shortCircuit: true }
    }
    return nextResolve(specifier, context)
  },
})

const mod = await import('../src/lib/usage-log-detail.ts')
const {
  buildUsageCostBreakdown,
  cacheHitRate,
  clientNameFromUserAgent,
  formatDurationMs,
  formatUsageDetailDate,
  formatUsdFine,
  modelColorClass,
  outputSpeedTokPerSec,
  recordCredits,
} = mod

const zh = JSON.parse(readFileSync(new URL('../src/i18n/locales/zh.json', import.meta.url), 'utf8'))
const en = JSON.parse(readFileSync(new URL('../src/i18n/locales/en.json', import.meta.url), 'utf8'))

test('费用明细按公开定价拆分输入/缓存读取/缓存写入/输出', () => {
  const pricing = { input: 5.0, cacheRead: 0.5, output: 25.0 }
  const { rows, totalCost } = buildUsageCostBreakdown(
    { inputTokens: 54320, outputTokens: 395, cacheReadInputTokens: 51870, cacheCreationInputTokens: 2263 },
    pricing,
  )
  assert.deepEqual(rows.map((r) => r.key), ['input', 'cacheRead', 'cacheWrite', 'output'])
  assert.deepEqual(rows.map((r) => r.tokens), [187, 51870, 2263, 395])
  // 输入 187 × 5/1e6, 缓存读 51870 × 0.5/1e6, 缓存写 2263 × 5×1.25/1e6, 输出 395 × 25/1e6
  assert.ok(Math.abs(rows[0].cost - 0.000935) < 1e-9)
  assert.ok(Math.abs(rows[1].cost - 0.025935) < 1e-9)
  assert.ok(Math.abs(rows[2].cost - 2263 * 6.25 / 1e6) < 1e-9)
  assert.ok(Math.abs(rows[3].cost - 0.009875) < 1e-9)
  assert.ok(Math.abs(totalCost - rows.reduce((s, r) => s + r.cost, 0)) < 1e-12)
})

test('无公开定价或旧记录缺缓存字段时仍返回用量且金额为 null / 0', () => {
  const { rows, totalCost } = buildUsageCostBreakdown(
    { inputTokens: 100, outputTokens: 20 },
    null,
  )
  assert.equal(totalCost, null)
  assert.deepEqual(rows.map((r) => r.tokens), [100, 0, 0, 20])
  assert.ok(rows.every((r) => r.cost === null))

  const legacy = buildUsageCostBreakdown(
    { inputTokens: 100, outputTokens: 20 },
    { input: 5.0, cacheRead: 0.5, output: 25.0 },
  )
  assert.deepEqual(legacy.rows.map((r) => r.tokens), [100, 0, 0, 20])
  assert.ok(legacy.totalCost > 0)
})

test('缓存读写越界时按总输入钳制，不产生负的普通输入', () => {
  const { rows } = buildUsageCostBreakdown(
    { inputTokens: 100, outputTokens: 0, cacheReadInputTokens: 80, cacheCreationInputTokens: 50 },
    { input: 1, cacheRead: 0.1, output: 1 },
  )
  assert.equal(rows[0].tokens, 0)
  assert.equal(rows[1].tokens, 80)
  assert.equal(rows[2].tokens, 20)
})

test('输出速度、耗时与日期格式化', () => {
  assert.equal(formatDurationMs(1200), '1.2s')
  assert.equal(formatDurationMs(65_000), '1m 05s')
  assert.equal(outputSpeedTokPerSec(395, 2000, 500), 395 / 1.5)
  assert.equal(outputSpeedTokPerSec(395, 2000, 2500), 395 / 2)
  assert.equal(outputSpeedTokPerSec(0, 2000, 500), null)
  assert.equal(outputSpeedTokPerSec(395, undefined, undefined), null)
  assert.equal(formatUsdFine(0.000579), '$0.000579')
  assert.equal(formatUsageDetailDate('bad', 'zh-CN'), '—')
  assert.ok(formatUsageDetailDate('2026-12-19T07:19:33Z', 'zh-CN').includes('2026'))
})

test('客户端识别、缓存命中率与 Credits 回退口径', () => {
  assert.equal(clientNameFromUserAgent('claude-cli/2.1.345 (external, cli)'), 'Claude Code')
  assert.equal(clientNameFromUserAgent('Codex CLI 1.0'), 'Codex CLI')
  assert.equal(clientNameFromUserAgent('curl/8.0'), 'curl')
  assert.equal(clientNameFromUserAgent(undefined), null)
  assert.equal(cacheHitRate({ inputTokens: 1000, cacheReadInputTokens: 250 }), 25)
  assert.equal(cacheHitRate({ inputTokens: 0 }), null)
  assert.equal(
    recordCredits({ model: 'claude-opus-4.6', estimatedCost: 1, creditsUsed: 2 }),
    2,
  )
  assert.ok(
    Math.abs(recordCredits({ model: 'claude-sonnet-4.5', estimatedCost: 1 }) - 1.43) < 1e-9,
  )
  assert.equal(modelColorClass('claude-opus-4.6'), 'text-brand')
  assert.equal(modelColorClass('claude-sonnet-4.5'), 'text-ok')
  assert.equal(modelColorClass('claude-haiku-5.5'), 'text-ink-2')
})

test('usageLogDetail i18n 文案在中英文词典中键对齐且非空', () => {
  const zhKeys = Object.keys(zh.usageLogDetail ?? {}).sort()
  const enKeys = Object.keys(en.usageLogDetail ?? {}).sort()
  assert.deepEqual(zhKeys, enKeys)
  assert.ok(zhKeys.length > 0)
  for (const key of zhKeys) {
    assert.equal(typeof zh.usageLogDetail[key], 'string')
    assert.ok(zh.usageLogDetail[key].trim().length > 0, `empty zh.usageLogDetail.${key}`)
    assert.equal(typeof en.usageLogDetail[key], 'string')
    assert.ok(en.usageLogDetail[key].trim().length > 0, `empty en.usageLogDetail.${key}`)
  }
})
