import assert from 'node:assert/strict'
import test from 'node:test'
import { cycleEstimate, officialCredits, officialRows, officialSummary, officialUsd, rank, splitTotals, summarize, unpriced } from '../src/lib/codex-usage.ts'

test('首次切换范围时保留数据和原天数，连续切换只展示已就绪的结果', async () => {
  const { selectUsageSnapshot } = await import('../src/hooks/use-usage-snapshot.ts')
  const account = { id: 1, createdAt: '2026-12-01' }
  const select = (previous, days, data) =>
    selectUsageSnapshot(previous, account, '2026-12-25', days, data)
  assert.equal(select(undefined, 1), undefined)
  const today = select(undefined, 1, { requests: 2 })
  for (const days of [7, 30, 90, 0]) assert.equal(select(today, days), today)
  const month = select(today, 30, { requests: 80 })
  assert.equal(month.days, 30)
  assert.equal(month.data.requests, 80)
  assert.equal(select(month, 1), month)
  assert.equal(select(month, 30, month.data), month)
})

test('切换账号、同编号重建或统计日变化时不沿用旧数据', async () => {
  const { selectUsageSnapshot } = await import('../src/hooks/use-usage-snapshot.ts')
  const account = { id: 1, createdAt: '2026-12-01' }
  const old = selectUsageSnapshot(undefined, account, '2026-12-25', 7, { rows: [] })
  assert.equal(selectUsageSnapshot(old, { ...account, id: 2 }, old.date, 1), undefined)
  assert.equal(selectUsageSnapshot(old, { ...account, createdAt: '2026-12-02' }, old.date, 1), undefined)
  assert.equal(selectUsageSnapshot(old, account, '2026-12-26', 1), undefined)
})

test('官方今日只统计 UTC 当天，缺失时不回退到最近一天，不改动周数据', () => {
  const rows = [
    { date: '2026-12-19', credits: 100 },
    { date: '2026-12-20', credits: 25 },
  ]
  assert.equal(officialSummary(officialRows(rows, '2026-12-20')).credits, 25)
  assert.deepEqual(officialRows(rows, '2026-12-21'), [])
  assert.equal(officialSummary(officialRows(rows)).credits, 125)
})

test('零积分区分有用量与无用量，优先展示 Token，其次轮次', () => {
  const day = { credits: 0, tokens: 2340000000, turns: 3700 }
  assert.deepEqual(officialSummary([day]), { credits: 0, incomplete: true, metric: 'tokens' })
  assert.equal(officialSummary([{ ...day, tokens: null }]).metric, 'turns')
  assert.equal(unpriced({ credits: 0, tokens: 0, turns: 0 }), false)
  assert.equal(officialUsd(0), '$0.0000')
  assert.equal(officialCredits(0), '0.00 credits')
  assert.equal(officialUsd(0.001 / 25), '<$0.0001')
  assert.equal(officialCredits(0.001), '<0.01 credits')
  assert.equal(officialUsd(25 / 25), '$1.0000')
})

test('部分日期无积分时保留已知合计，但不按残缺数据推算周期额度', () => {
  const rows = [
    { date: '2026-12-09', credits: 25, tokens: 100, turns: 1 },
    { date: '2026-12-10', credits: 0, tokens: 200, turns: 1 },
  ]
  assert.deepEqual(officialSummary(rows), { credits: 25, incomplete: true, metric: 'credits' })
  const history = { rows, start: '2026-12-01', end: '2026-12-10', creditsPerUsd: 25 }
  const usage = { reset7dAt: '2026-12-12T00:00:00Z', percent7d: 52 }
  assert.equal(cycleEstimate(history, usage, Date.parse('2026-12-10T12:00:00Z')), null)
})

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

test('按客户端拆分累加整个窗口的 credits 与轮次，按金额降序并列按轮次降序', async () => {
  const { splitClientTotals } = await import('../src/lib/codex-usage.ts')
  const rows = [
    { clients: { CODEX_CLI: { credits: 0, turns: 100 }, CODEX_DESKTOP_APP: { credits: 5, turns: 2 } } },
    { clients: { CODEX_CLI: { credits: 0, turns: 50 }, CODEX_DESKTOP_APP: { credits: 1, turns: 1 } } },
  ]
  const result = splitClientTotals(rows)
  assert.equal(result[0].client, 'CODEX_DESKTOP_APP')
  assert.equal(result[0].credits, 6)
  assert.equal(result[0].turns, 3)
  assert.equal(result[1].client, 'CODEX_CLI')
  assert.equal(result[1].credits, 0)
  assert.equal(result[1].turns, 150)
  assert.deepEqual(splitClientTotals([]), [])
})
