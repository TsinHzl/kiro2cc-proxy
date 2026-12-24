// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement as h } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { createServer } from 'vite'

test('模型列表首屏跟随账号来源，Codex 关闭时回退 Kiro', async (t) => {
  const server = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  // i18n 初始化时需要读取浏览器语言偏好。
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true, value: { getItem: () => null },
  })
  const { ModelListPage } = await server.ssrLoadModule('/src/components/model-list-page.tsx')
  const client = new QueryClient()
  for (const [key, id] of [['models', 'kiro-only'], ['codexAccountModels', 'codex-only']]) {
    client.setQueryData([key], {
      data: [{ id, display_name: id, owned_by: 'demo', max_tokens: 1000 }],
      succeeded: 1, failed: 0,
    })
  }
  function render(initialProvider, enabled) {
    client.setQueryData(['codexEnabled'], { enabled })
    return renderToStaticMarkup(h(QueryClientProvider, { client }, h(ModelListPage, { initialProvider })))
  }
  assert.ok(render('codex', true).includes('codex-only'))
  assert.ok(render('kiro', true).includes('kiro-only'))
  assert.ok(render('codex', false).includes('kiro-only'))
})
