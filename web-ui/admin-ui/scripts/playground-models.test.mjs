import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import ts from 'typescript'
import { createElement as h } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { createServer } from 'vite'

const source = readFileSync(new URL('../src/hooks/use-credentials.ts', import.meta.url), 'utf8')
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
})

function query(key, state = {}) {
  const calls = []
  const dependencies = {
    '@/api/credentials': { getCredentialModels: id => ({ data: [{ id: `kiro-${id}` }] }) },
    '@/api/codex': { getCodexAccountModels: id => ({ data: [{ id: `codex-${id}` }], failed: 0 }) },
    '@tanstack/react-query': {
      useQuery: options => {
        if (options.queryKey[0] === 'credentials') {
          return { data: { credentials: [{ id: 1 }, { id: 2 }] }, isError: false, isPending: false }
        }
        if (!options.enabled) return {}
        calls.push(options.queryKey)
        return { data: options.queryFn(), isSuccess: true, ...state }
      },
      useQueries: ({ queries }) => queries.map(q => {
        calls.push(q.queryKey)
        return { data: q.queryFn(), isSuccess: true }
      }),
    },
  }
  const hooks = {}
  new Function('require', 'exports', outputText)(id => dependencies[id], hooks)
  return { calls, models: hooks.usePlaygroundModels(key).models.map(m => m.id) }
}

test('已选 Key 失效提示重新选择，不自动改用其他 Key；首次进入仍选可用 Key', async (t) => {
  const server = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  let keyId = 9
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: { getItem: k => k === 'playground:v1:config' ? JSON.stringify({ keyId }) : null },
  })
  t.after(() => { delete globalThis.localStorage })
  const { PlaygroundPage } = await server.ssrLoadModule('/src/components/playground/playground-page.tsx')
  globalThis.window = { matchMedia: () => ({ matches: false }) }
  t.after(() => { delete globalThis.window })
  const client = new QueryClient()
  client.setQueryData(['apiKeys'], [{ id: 2, enabled: true, name: '备用' }])
  client.setQueryData(['credentials'], { credentials: [{ id: 1, disabled: false }] })
  client.setQueryData(['credential-models', 1], { data: [{ id: 'test-model' }] })
  const render = () => renderToStaticMarkup(h(QueryClientProvider, { client }, h(PlaygroundPage)))
  const expired = render()
  assert.ok(expired.includes('请重新选择 API Key'))
  assert.ok(!expired.includes('请先在 API Keys 页面创建'))
  assert.ok(!expired.includes('test-model'))
  keyId = null
  assert.ok(render().includes('test-model'))
})

test('仅绑定 Codex 时不查询同编号 Kiro，缓存按 Key 和账号绑定隔离', () => {
  const key = { id: 7, boundCodexIds: [2], boundCredentialIds: [] }
  const first = query(key)
  assert.deepEqual(first.models, ['codex-7'])
  assert.equal(first.calls.length, 1)
  assert.notDeepEqual(query({ ...key, id: 8 }).calls, first.calls)
  assert.notDeepEqual(query({ ...key, boundCodexIds: [1] }).calls, first.calls)
  assert.deepEqual(query(key, { isFetching: true }).models, [])
  assert.deepEqual(query(key, { isSuccess: false, isError: true }).models, [])
  assert.deepEqual(query(key, { data: { data: [], failed: 0 } }).models, [])
})

test('未绑定只用 Kiro，混绑不查询任何模型', () => {
  assert.deepEqual(query({ id: 7 }).models, ['kiro-1', 'kiro-2'])
  assert.deepEqual(query({ id: 7, boundCredentialIds: [2] }).models, ['kiro-2'])
  assert.deepEqual(query({ id: 7, boundCredentialIds: [1], boundCodexIds: [2] }), { calls: [], models: [] })
  assert.deepEqual(query({ id: 7, boundCredentialIds: [1], boundCodexIds: [1] }), { calls: [], models: [] })
  assert.deepEqual(query(null).models, [])
})
