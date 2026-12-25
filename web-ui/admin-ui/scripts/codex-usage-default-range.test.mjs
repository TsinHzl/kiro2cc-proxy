// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { createServer } from 'vite'

test('Codex 使用详情弹窗默认选中今日范围', async (t) => {
  const server = await createServer({
    plugins: [
      {
        name: 'mock-dialog-and-children',
        enforce: 'pre',
        resolveId(source, importer) {
          if (source === '@/components/ui/dialog' || source.endsWith('/src/components/ui/dialog.tsx')) return '\0mock-dialog'
          if (importer?.endsWith('/components/codex/codex-usage-dialog.tsx') && (source === './local-usage' || source === './official-usage' || source === './codex-reset-credits-section')) {
            return '\0mock-children'
          }
          return null
        },
        load(id) {
          if (id === '\0mock-dialog') {
            return "export const Dialog = ({ children }) => children; export const DialogContent = ({ children }) => children; export const DialogTitle = ({ children }) => children;"
          }
          if (id === '\0mock-children') {
            return "export const LocalUsage = () => null; export const OfficialUsage = () => null; export const CodexResetCreditsSection = () => null;"
          }
          return null
        },
      },
    ],
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true, value: { getItem: () => null },
  })
  const { CodexUsageDialog } = await server.ssrLoadModule('/src/components/codex/codex-usage-dialog.tsx')
  const account = {
    id: 1, email: 'demo@example.com', status: 'active', chatgptAccountId: 'acct',
    usage: { percent5h: null, reset5hAt: null, percent7d: null, reset7dAt: null, updatedAt: null },
  }
  const client = new QueryClient()
  const html = renderToStaticMarkup(
    createElement(QueryClientProvider, { client }, createElement(CodexUsageDialog, { account, onClose: () => {} })),
  )
  const selected = [...html.matchAll(/<button[^>]*role="radio"[^>]*aria-checked="true"[^>]*>([\s\S]*?)<\/button>/g)]
    .map(([, label]) => label.replace(/<[^>]+>/g, ''))
  assert.deepEqual(selected, ['概览', '今日'])
  assert.ok(html.includes('今日使用统计（北京时间）'))
})
