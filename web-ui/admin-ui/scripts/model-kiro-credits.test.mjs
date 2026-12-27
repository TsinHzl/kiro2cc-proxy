import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement as h } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { createServer } from 'vite'

const baseRows = [
  { model: 'claude-opus-4.6', requests: 1, inputTokens: 100, outputTokens: 10, cost: 1, credits: 2, kiroCredits: 2, creditsSaved: 0 },
  { model: 'gpt-6.3-astra', requests: 1, inputTokens: 100, outputTokens: 10, cost: 1, credits: 1.43, kiroCredits: null, creditsSaved: 0 },
]

async function renderBoth(t, rows) {
  const server = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => null } })
  t.after(() => { delete globalThis.localStorage })
  await server.ssrLoadModule('/src/i18n/index.ts')
  const { ModelAggPanel } = await server.ssrLoadModule('/src/components/model-agg-panel.tsx')
  const { ApiKeyDetailPage } = await server.ssrLoadModule('/src/components/api-key-detail-page.tsx')

  const aggClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  aggClient.setQueryData(['usageByModel', null, null, null, null, null, null, null], rows)
  const aggHtml = renderToStaticMarkup(h(QueryClientProvider, { client: aggClient }, h(ModelAggPanel, {})))

  const detailClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  detailClient.setQueryData(['apiKeys'], [])
  detailClient.setQueryData(['apiKeyUsage'], [{ apiKeyId: 1, totalRequests: rows.length, totalInputTokens: 100, totalOutputTokens: 10, totalCost: 1, totalCredits: 1, totalCreditsSaved: 0, byModel: rows }])
  detailClient.setQueryData(['apiKeyUsageRecords', 1, 1, 100], { records: [], total: 0, totalPages: 1 })
  const detailHtml = renderToStaticMarkup(h(QueryClientProvider, { client: detailClient }, h(ApiKeyDetailPage, { keyId: 1, onBack: () => {} })))
  return { aggHtml, detailHtml }
}

function lastColumnValues(html) {
  return [...html.matchAll(/<tr[^>]*>(.*?)<\/tr>/gs)]
    .map(m => [...m[1].matchAll(/<td[^>]*>(.*?)<\/td>/gs)])
    .filter(cols => cols.length >= 6)
    .map(cols => cols[cols.length - 1][1].replace(/<[^>]+>/g, '').trim())
}

test('ModelAggPanel 与 ApiKeyDetailPage 的 Kiro Credits 支持数值、null、缺字段且不抛错', async (t) => {
  const { aggHtml, detailHtml } = await renderBoth(t, baseRows)
  assert.deepEqual(lastColumnValues(aggHtml), ['2.0000', '—'])
  assert.deepEqual(lastColumnValues(detailHtml), ['2.0000', '—'])
  assert.ok(!aggHtml.includes('1.4300') && !detailHtml.includes('1.4300'))

  const legacy = [{ model: 'legacy-model', requests: 1, inputTokens: 100, outputTokens: 10, cost: 1, credits: 9.99, creditsSaved: 0 }]
  const legacyResult = await renderBoth(t, legacy)
  assert.deepEqual(lastColumnValues(legacyResult.aggHtml), ['—'])
  assert.deepEqual(lastColumnValues(legacyResult.detailHtml), ['—'])
})
