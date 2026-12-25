// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

test('概览页今日概览显示 5h 与 7d 下次重置时间', async (t) => {
  const server = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true, value: { getItem: () => null },
  })
  const { LocalUsage } = await server.ssrLoadModule('/src/components/codex/local-usage.tsx')
  const totals = { requests: 1, inputTokens: 10, outputTokens: 5, cacheReadTokens: 0, reasoningTokens: 0, cost: 1 }
  const stats = {
    fromDate: '2026-12-01', toDate: '2026-12-25', total: totals,
    history: { '2026-12-25': totals }, models: [{ ...totals, model: 'demo' }], byApiKey: [], retried: 0,
    quality: {
      completedRequests: 1, avgDurationMs: 1000, durationSamples: 1, avgFirstTokenMs: 100,
      firstTokenSamples: 1, p95DurationMs: 1000, streamRate: 1, streamRequests: 1,
    },
  }
  const render = (percent5h, reset5hAt = '2099-01-02T03:04:05Z') => renderToStaticMarkup(createElement(LocalUsage, {
    stats, tab: 'overview', days: 30,
    usage: {
      percent5h, reset5hAt,
      percent7d: 20, reset7dAt: '2099-01-03T04:05:06Z', updatedAt: null,
    },
  }))
  const html = render(10)
  assert.ok(html.includes('5h 下次重置'))
  assert.ok(html.includes('2099-01-02 11:04:05'))
  assert.ok(html.includes('7d 下次重置'))
  assert.ok(html.includes('2099-01-03 12:05:06'))
  const weekly = render(null)
  assert.doesNotMatch(weekly, /5h 下次重置|2099-01-02 11:04:05/)
  assert.ok(weekly.includes('7d 下次重置'))
  for (const used of [0, 100]) {
    assert.ok(render(used, null).includes('5h 下次重置'))
  }
})
