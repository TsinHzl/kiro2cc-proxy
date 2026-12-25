import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

test('日志归属地优先显示城市，缺少城市时显示省份，省市都缺失时只显示国家', async (t) => {
  const server = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true, value: { getItem: () => null },
  })
  const { UsageLogTable } = await server.ssrLoadModule('/src/components/usage-log-table.tsx')
  const clientIp = '192.0.2.1'
  const records = [{
    clientIp, createdAt: '2026-01-01T00:00:00Z', model: 'demo',
    inputTokens: 1, outputTokens: 1, estimatedCost: 0, durationMs: 100,
  }]
  function render(regionName, city) {
    const geoMap = new Map([[clientIp, { country: '中国', regionName, city }]])
    return renderToStaticMarkup(createElement(UsageLogTable, { records, geoMap, isLoading: false }))
  }

  assert.ok(render('安徽省', '').includes('>中国·安徽省<'))
  assert.ok(render('浙江省', '杭州市').includes('>中国·杭州市<'))
  assert.ok(render('', '').includes('>中国<'))
})
