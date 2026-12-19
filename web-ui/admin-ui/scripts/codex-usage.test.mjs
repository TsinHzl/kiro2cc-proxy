import assert from 'node:assert/strict'
import test from 'node:test'
import { cycleEstimate, rank, splitTotals, summarize } from '../src/lib/codex-usage.ts'

test('官方拆分按日累加，周期估算排除过期窗口和过小百分比', () => {
  const now = Date.parse('2026-12-10T12:00:00Z')
  const usage = { reset7dAt: '2026-12-12T00:00:00Z', percent7d: 50 }
  const rows = [
    { date: '2026-12-04', credits: 500, clients: { web: 500 } },
    { date: '2026-12-10', credits: 25, clients: { web: 5, cli: 20 } },
  ]
  const history = { start: '2026-12-01', end: '2026-12-10', creditsPerUsd: 25, rows }
  assert.deepEqual(splitTotals(rows, 'clients'), [['web', 505], ['cli', 20]])
  assert.deepEqual(cycleEstimate(history, usage, now), { used: 1, estimate: 2, uncertain: false })
  assert.equal(cycleEstimate(history, { ...usage, percent7d: 0.5 }, now), null)
  assert.equal(cycleEstimate(history, usage, now + 7 * 86400000), null)
})

test('日均只算活跃天，费用峰值与请求峰值独立计算', () => {
  const a = { requests: 2, inputTokens: 20, outputTokens: 10, cost: 8 }
  const b = { requests: 4, inputTokens: 4, outputTokens: 6, cost: 2 }
  const stats = summarize({
    total: { requests: 6, inputTokens: 24, outputTokens: 16, cost: 10 },
    history: { '2026-11-03': b, '2026-11-01': a, '2026-11-02': { requests: 0 } },
    models: [a, b],
  })
  assert.deepEqual([stats.active, stats.avgCost, stats.avgRequests, stats.avgTokens], [2, 5, 3, 20])
  assert.equal(stats.peakCost.date, '2026-11-01')
  assert.equal(stats.peakRequests.date, '2026-11-03')
  assert.equal(stats.topModel, b)
  assert.equal(rank([b, a], 'tokens')[0], a)
})

test('无数据不生成日均；趋势截取最近 60 个活跃日不改变统计天数', () => {
  assert.equal(summarize({ history: {}, models: [] }).avgCost, null)
  const total = { requests: 1, inputTokens: 1, outputTokens: 1, cost: 1 }
  const history = Object.fromEntries(Array.from({ length: 61 }, (_, i) =>
    [new Date(Date.UTC(2026, 0, i + 1)).toISOString().slice(0, 10), total]))
  const result = summarize({ history, models: [], total })
  assert.equal(result.active, 61)
  assert.equal(result.trend.length, 60)
  assert.equal(result.trend[0].date, '2026-01-02')
})
