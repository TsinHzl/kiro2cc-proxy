// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

test('Kiro 账号页只展示五栏，保留三个今日统计入口', async t => {
  const server = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => null } })
  const { AccountMetrics } = await server.ssrLoadModule('/src/components/account-metrics.tsx')
  const render = overrides => renderToStaticMarkup(createElement(AccountMetrics, {
    total: 6, enabledCount: 5, disabledCount: 1, abnormalCount: 0,
    creditsTotal: 598.62, creditsLimit: 831, creditsQueried: 5, avgRemainingPercent: 86,
    todayRequests: 10, requestsDeltaPercent: null, requestTrend: [],
    todayTokens: 215200, todayInputTokens: 212600, todayOutputTokens: 2600,
    todayCredits: 0.71, todayCacheRatePercent: 80.5, creditsDeltaPercent: null, creditsTrend: [],
    cumulativeFailures: 0, cumulativeFailureRate: 0, onTodayClick() {},
    ...overrides,
  }))
  const html = render({})
  const credits = markup => markup.slice(markup.indexOf('全局剩余积分'), markup.indexOf('今日调用'))
    .replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ')
  assert.match(credits(html), /598\.62 \/ 831 5\/6 已查询 86%/)
  assert.match(credits(render({ creditsTotal: 0, avgRemainingPercent: 0 })), / 0 \/ 831 /)
  assert.match(credits(render({ creditsTotal: 31.5, creditsLimit: 50, creditsQueried: 1 })), /31\.5 \/ 50 1\/6 已查询/)
  const empty = credits(render({ creditsTotal: null, creditsLimit: null, creditsQueried: 0, avgRemainingPercent: null }))
  assert.match(empty, /— 尚未查询/)
  assert.doesNotMatch(empty, /\//)
  const labels = [...html.matchAll(/<span class="min-w-0 truncate">([^<]+)<\/span>/g)].map(m => m[1])
  assert.deepEqual(labels, ['账号池', '全局剩余积分', '今日调用', '今日 Tokens', '今日消耗积分'])
  assert.equal(html.match(/<button\b/g)?.length, 3)
})

test('账号请求次数保留小整数，按 k、M、B 缩写并在舍入时进位', async t => {
  const server = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => null } })
  const { formatRequests } = await server.ssrLoadModule('/src/lib/locale.ts')
  for (const [count, expected] of [
    [0, '0'], [999, '999'], [1000, '1k'], [1250, '1.25k'], [7999, '8k'],
    [999999, '1M'], [1000000, '1M'], [1234567, '1.23M'], [1000000000, '1B'],
  ]) {
    assert.equal(formatRequests(count), expected)
  }
})
