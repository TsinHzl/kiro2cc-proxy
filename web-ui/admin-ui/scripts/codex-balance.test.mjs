import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { createServer } from 'vite'

test('Codex 额度详情区分未知与零，展示完整标识、累计用量且不输出令牌', async t => {
  const server = await createServer({
    plugins: [{
      name: 'inline-dialog',
      enforce: 'pre',
      resolveId(source) {
        if (source === '@/components/ui/dialog' || source.endsWith('/src/components/ui/dialog.tsx')) return '\0dialog'
      },
      load(id) {
        if (id === '\0dialog') return 'export const Dialog = p => p.children, DialogContent = Dialog, DialogTitle = Dialog'
      },
    }],
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => null } })
  const { CodexBalanceDialog } = await server.ssrLoadModule('/src/components/codex/codex-balance-dialog.tsx')
  const account = {
    id: 7, status: 'active', planType: 'plus', email: 'long-name@example.test',
    chatgptAccountId: 'acct-123456789012345678901234567890', atOnly: true,
    accessToken: 'never-render-this', refreshToken: 'never-render-this',
    usage: { percent5h: null, percent7d: 0, reset5hAt: null, reset7dAt: null },
    todayRequests: 1, todayTokens: 4, successRequests: 22, errorRequests: 3,
    rateLimitHits: 2, inputTokens: 12345, outputTokens: 100,
  }
  const client = new QueryClient()
  client.setQueryData(['codexAccountModels', 7], {
    data: [{ id: 'gpt-5.5', input_types: ['TEXT', 'IMAGE'] }], succeeded: 1, failed: 0,
  })
  const render = item => renderToStaticMarkup(
    createElement(QueryClientProvider, { client }, createElement(CodexBalanceDialog, { account: item, onClose() {} })),
  )
  const html = render(account)
  assert.equal(html.match(/role="progressbar"/g)?.length, 1)
  assert.ok(html.includes('100.0%') && html.includes('7 天额度'))
  assert.doesNotMatch(html, /5 小时额度|未获取/)
  assert.ok(html.includes('支持模型') && html.includes('1 个模型') && html.includes('gpt-5.5'))
  assert.ok(html.includes('aria-label="文本"') && html.includes('aria-label="图像"'))
  for (const percent5h of [0, 100]) {
    const both = render({ ...account, usage: { ...account.usage, percent5h } })
    assert.ok(both.includes('5 小时额度'))
    assert.equal(both.match(/role="progressbar"/g)?.length, 2)
  }
  client.setQueryData(['codexAccountModels', 8], { data: [], succeeded: 1, failed: 0 })
  const empty = render({ ...account, id: 8 })
  assert.ok(empty.includes('该账号未返回可用模型') && !empty.includes('gpt-5.5'))
  assert.ok(html.includes(account.email) && html.includes(account.chatgptAccountId))
  assert.ok(html.includes('>25<') && html.includes('>12,445<'))
  assert.doesNotMatch(html, /never-render-this|Invalid Date|NaN/)
})

test('Codex 额度卡保留当前占用，今日使用取整且不显示环形图', async t => {
  const server = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => null } })
  const { CodexAccountsPage } = await server.ssrLoadModule('/src/components/codex/codex-accounts-page.tsx')
  const client = new QueryClient()
  for (const [todayPercent7d, expected, rowValue] of [
    [8, '8%', '8%'], [8.6, '9%', '8.6%'], [0, '0%', '0%'], [null, '—', '—'],
    [108.25, '108%', '108.3%'],
  ]) {
    const account = {
      id: 1, status: 'active', disabled: false, email: 'demo@example.test', planType: 'plus',
      usage: { percent5h: null, percent7d: 2, reset5hAt: null, reset7dAt: null },
      todayRequests: 1, todayTokens: 4, successRequests: 1, errorRequests: 0,
      rateLimitHits: 0, inputTokens: 3, outputTokens: 1, todayPercent7d,
    }
    client.setQueryData(['codexAccounts'], { accounts: [account] })
    const html = renderToStaticMarkup(
      createElement(QueryClientProvider, { client }, createElement(CodexAccountsPage, { onOpenDocs() {} })),
    )
    const metric = html.slice(html.indexOf('平均额度占用'), html.indexOf('今日请求'))
    assert.ok(metric.includes('2.0%') && metric.includes(`今日使用 ${expected}`))
    assert.doesNotMatch(metric, /id="ring-/)
    const rows = html.slice(html.indexOf('<tbody'), html.indexOf('</tbody>'))
    const label = `今日（北京时间）：1 次请求 / 4 tokens；今日已用周额度（服务器本地时间）：${rowValue}`
    assert.ok(rows.includes(`title="${label}"`))
    assert.ok(rows.includes(`aria-label="${label}"`))
    assert.ok(rows.includes(`>今日已用周额度</span><span class="font-semibold text-ink-2">${rowValue}</span>`))
  }
})
