// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'

// 纯函数模块带 `@/types/api` 类型导入（编译期擦除但仍需解析）；提供空模块供 node 解析
registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === '@/types/api') {
      return { url: 'data:text/javascript,export {}', shortCircuit: true }
    }
    return nextResolve(specifier, context)
  },
})

const mod = await import('../src/lib/account-usage.ts')
const {
  USAGE_RANGE_OPTIONS,
  usageRangeToDays,
  rangeSummaryText,
  usageMetricValue,
  sortUsageModels,
  sortUsageKeys,
  pickTopModel,
  keyDisplayName,
  buildUsageDayWindow,
  buildAllRangePoints,
  shouldShowTrendEmpty,
  errorRateTone,
  latencyTone,
  qualityValueOrDash,
  jumpRangeForLogs,
  formatAvgDuration,
  formatRatePercent,
  thinkingShare,
} = mod

const zh = JSON.parse(readFileSync(new URL('../src/i18n/locales/zh.json', import.meta.url), 'utf8'))
const en = JSON.parse(readFileSync(new URL('../src/i18n/locales/en.json', import.meta.url), 'utf8'))

test('区间选项与 days 映射', () => {
  assert.deepEqual(
    USAGE_RANGE_OPTIONS.map((o) => [o.key, o.days]),
    [
      ['7', 7],
      ['30', 30],
      ['90', 90],
      ['all', 0],
    ],
  )
  assert.equal(usageRangeToDays('7'), 7)
  assert.equal(usageRangeToDays('30'), 30)
  assert.equal(usageRangeToDays('90'), 90)
  assert.equal(usageRangeToDays('all'), 0)
  const t = (key, options) => `${key}:${JSON.stringify(options ?? {})}`
  assert.equal(rangeSummaryText('all', 0, t), 'usageDetail.rangeSummaryAll:{}')
  assert.equal(rangeSummaryText('7', 7, t), 'usageDetail.rangeSummaryDays:{"days":7}')
  assert.equal(rangeSummaryText('30', 30, t), 'usageDetail.rangeSummaryDays:{"days":30}')
})

test('模型指标取值与排序（含并列规则）', () => {
  const a = { model: 'b', requests: 10, inputTokens: 100, outputTokens: 50, cacheReadTokens: 0, cost: 1, credits: 5, creditsSaved: 0 }
  const b = { model: 'a', requests: 10, inputTokens: 200, outputTokens: 50, cacheReadTokens: 0, cost: 2, credits: 2, creditsSaved: 0 }
  const c = { model: 'c', requests: 20, inputTokens: 10, outputTokens: 10, cacheReadTokens: 0, cost: 0.5, credits: 9, creditsSaved: 0 }
  assert.equal(usageMetricValue(a, 'tokens'), 150)
  assert.equal(usageMetricValue(a, 'requests'), 10)
  assert.equal(usageMetricValue(a, 'cost'), 1)
  assert.deepEqual(sortUsageModels([a, b, c], 'requests').map((m) => m.model), ['c', 'a', 'b'])
  assert.deepEqual(sortUsageModels([a, b, c], 'tokens').map((m) => m.model), ['a', 'b', 'c'])
  assert.deepEqual(sortUsageModels([a, b, c], 'cost').map((m) => m.model), ['a', 'b', 'c'])
})

test('按 Key 排序、显示名与最高模型并列规则', () => {
  const k1 = { apiKeyId: 3, apiKeyName: '主', apiKeyMasked: null, requests: 5, inputTokens: 10, outputTokens: 10, cost: 1, credits: 1 }
  const k2 = { apiKeyId: 1, apiKeyName: null, apiKeyMasked: null, requests: 5, inputTokens: 10, outputTokens: 10, cost: 2, credits: 1 }
  const k0 = { apiKeyId: 0, apiKeyName: null, apiKeyMasked: null, requests: 1, inputTokens: 10, outputTokens: 10, cost: 9, credits: 1 }
  assert.deepEqual(sortUsageKeys([k1, k2, k0], 'requests').map((k) => k.apiKeyId), [1, 3, 0])
  assert.deepEqual(sortUsageKeys([k1, k2, k0], 'cost').map((k) => k.apiKeyId), [0, 1, 3])
  const t = (key) => key
  assert.equal(keyDisplayName({ ...k0 }, t), 'usageDetail.mainKey')
  assert.equal(keyDisplayName({ ...k2 }, t), 'Key #1')
  assert.equal(keyDisplayName({ ...k1 }, t), '主')

  const m1 = { model: 'm1', requests: 5, inputTokens: 1, outputTokens: 1, cacheReadTokens: 0, cost: 0, credits: 2, creditsSaved: 0 }
  const m2 = { model: 'm2', requests: 5, inputTokens: 1, outputTokens: 1, cacheReadTokens: 0, cost: 0, credits: 4, creditsSaved: 0 }
  const m3 = { model: 'm3', requests: 9, inputTokens: 1, outputTokens: 1, cacheReadTokens: 0, cost: 0, credits: 1, creditsSaved: 0 }
  assert.equal(pickTopModel([m1, m2, m3]).model, 'm3')
  assert.equal(pickTopModel([m1, m2]).model, 'm2')
  assert.equal(pickTopModel([]), null)
})

test('趋势零填充、全部范围点列与空态判定', () => {
  const history = [
    { date: '2026-10-18', requests: 1, inputTokens: 1, outputTokens: 1, cacheReadTokens: 0, cost: 1, credits: 3, creditsSaved: 0 },
    { date: '2026-10-20', requests: 1, inputTokens: 1, outputTokens: 1, cacheReadTokens: 0, cost: 1, credits: 5, creditsSaved: 0 },
  ]
  const win = buildUsageDayWindow(history, 3, '2026-10-18')
  assert.deepEqual(win, [
    { date: '2026-10-18', credits: 3 },
    { date: '2026-10-19', credits: 0 },
    { date: '2026-10-20', credits: 5 },
  ])
  assert.deepEqual(buildUsageDayWindow(history, 0, '2026-10-18'), [])
  assert.deepEqual(buildAllRangePoints([history[1], history[0]]), [
    { date: '2026-10-18', credits: 3 },
    { date: '2026-10-20', credits: 5 },
  ])
  assert.equal(shouldShowTrendEmpty(win, 0), true)
  assert.equal(shouldShowTrendEmpty([{ credits: 0 }, { credits: 0 }], 2), true)
  assert.equal(shouldShowTrendEmpty([{ credits: 5 }], 1), true)
  assert.equal(shouldShowTrendEmpty(win, 2), false)
})

test('质量档位阈值与占位符', () => {
  assert.equal(errorRateTone(0, 0), 'neutral')
  assert.equal(errorRateTone(2.9, 10), 'ok')
  assert.equal(errorRateTone(3, 10), 'warn')
  assert.equal(errorRateTone(10, 10), 'danger')
  assert.equal(latencyTone(100, 0, 2000, 5000), 'neutral')
  assert.equal(latencyTone(1999, 1, 2000, 5000), 'neutral')
  assert.equal(latencyTone(2000, 1, 2000, 5000), 'warn')
  assert.equal(latencyTone(5000, 1, 2000, 5000), 'danger')
  assert.equal(latencyTone(10000, 1, 10000, 30000), 'warn')
  assert.equal(latencyTone(30000, 1, 10000, 30000), 'danger')
  assert.equal(qualityValueOrDash('1.0%', 0), '–')
  assert.equal(qualityValueOrDash('1.0%', 3), '1.0%')
})

test('查看日志范围映射与格式化', () => {
  const cstDate = (daysAgo) => `cst-${daysAgo}`
  const stats = { fromDate: '2026-01-01', toDate: '2026-10-20' }
  assert.deepEqual(jumpRangeForLogs('7', stats, '2026-10-20', cstDate), { kind: 'preset', range: '7' })
  assert.deepEqual(jumpRangeForLogs('30', stats, '2026-10-20', cstDate), { kind: 'preset', range: '30' })
  assert.deepEqual(jumpRangeForLogs('90', stats, '2026-10-20', cstDate), {
    kind: 'custom',
    from: 'cst-89',
    to: '2026-10-20',
  })
  assert.deepEqual(jumpRangeForLogs('all', stats, '2026-10-20', cstDate), {
    kind: 'custom',
    from: '2026-01-01',
    to: '2026-10-20',
  })
  assert.equal(jumpRangeForLogs('all', null, '2026-10-20', cstDate), null)
  assert.equal(formatAvgDuration(12345, 3), '12.35s')
  assert.equal(formatAvgDuration(12345, 0), '–')
  assert.equal(formatRatePercent(12.345), '12.3%')
  assert.equal(thinkingShare({ thinkingTokenRate: 15 }, 200), '15.0%')
  assert.equal(thinkingShare({ thinkingTokenRate: 15 }, 0), '–')
})

test('usageDetail i18n 文案在中英文词典中键对齐且非空', () => {
  const zhKeys = Object.keys(zh.usageDetail ?? {}).sort()
  const enKeys = Object.keys(en.usageDetail ?? {}).sort()
  assert.deepEqual(zhKeys, enKeys)
  assert.ok(zhKeys.length > 0)
  for (const key of zhKeys) {
    assert.equal(typeof zh.usageDetail[key], 'string')
    assert.ok(zh.usageDetail[key].trim().length > 0, `empty zh.usageDetail.${key}`)
    assert.equal(typeof en.usageDetail[key], 'string')
    assert.ok(en.usageDetail[key].trim().length > 0, `empty en.usageDetail.${key}`)
  }
  assert.ok(typeof zh.credentials?.viewUsage === 'string' && zh.credentials.viewUsage.trim().length > 0)
  assert.ok(typeof en.credentials?.viewUsage === 'string' && en.credentials.viewUsage.trim().length > 0)
})
