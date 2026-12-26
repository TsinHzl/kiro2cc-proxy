// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { createElement as h } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { createServer } from 'vite'

const zh = JSON.parse(readFileSync(new URL('../src/i18n/locales/zh.json', import.meta.url), 'utf8'))
const en = JSON.parse(readFileSync(new URL('../src/i18n/locales/en.json', import.meta.url), 'utf8'))

test('今日和昨日在时钟变化时仍各自使用同一个单日区间', async (t) => {
  const server = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true, value: { getItem: () => null },
  })
  t.after(() => { delete globalThis.localStorage })
  const { DailyStatsPage } = await server.ssrLoadModule('/src/components/daily-stats-page.tsx')
  const originalNow = Date.now
  for (const range of ['today', 'yesterday']) {
    const client = new QueryClient()
    const props = { range, apiKeyId: null, credentialId: null, model: null, source: null }
    // 放大跨日窗口：每次独立读时都跨过一个北京时间零点。
    let now = Date.parse('2026-12-25T15:59:59.999Z')
    try {
      Date.now = () => (now += 86_400_000)
      const html = renderToStaticMarkup(h(QueryClientProvider, { client }, h(DailyStatsPage, props)))
      const date = html.match(/(\d{4}-\d{2}-\d{2}) · UTC\+8/)?.[1]
      assert.ok(date)
      assert.ok(html.includes(`${date} — ${date}`), range)
    } finally {
      Date.now = originalNow
    }
  }
})

test('dailyStats i18n 文案在中英文词典中保持键对齐且非空', () => {
  const zhKeys = Object.keys(zh.dailyStats ?? {}).sort()
  const enKeys = Object.keys(en.dailyStats ?? {}).sort()
  assert.deepEqual(zhKeys, enKeys)
  assert.ok(zhKeys.length > 0)
  for (const key of zhKeys) {
    assert.equal(typeof zh.dailyStats[key], 'string')
    assert.ok(zh.dailyStats[key].trim().length > 0, `empty zh.dailyStats.${key}`)
    assert.equal(typeof en.dailyStats[key], 'string')
    assert.ok(en.dailyStats[key].trim().length > 0, `empty en.dailyStats.${key}`)
  }
})

test('dailyStats.rangeDaysShort 正确支持 {{days}} 占位符与紧凑英文缩写', () => {
  for (const days of [7, 30]) {
    assert.equal(zh.dailyStats.rangeDaysShort.replace('{{days}}', String(days)), `${days} 天`)
    assert.equal(en.dailyStats.rangeDaysShort.replace('{{days}}', String(days)), `${days}d`)
  }
})
