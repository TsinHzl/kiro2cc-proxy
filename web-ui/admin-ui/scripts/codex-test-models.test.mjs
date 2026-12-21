// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import ts from 'typescript'

const source = readFileSync(new URL('../src/hooks/use-codex.ts', import.meta.url), 'utf8')
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
})

function loadHooks() {
  const calls = []
  const dependencies = {
    '@/api/codex': {
      getCodexAccountSupportedModels: id => ({ data: [{ id: `gpt-${id}` }], succeeded: 1, failed: 0 }),
      testCodexAccount: (id, model, signal) => ({ data: { id, model, signal } }),
      getCodexAccountModels: () => ({ data: [] }),
      getCodexAccounts: () => ({ accounts: [], total: 0 }),
      getCodexEnabled: () => ({ enabled: true }),
      getCodexResetCredits: id => ({ id }),
      importCodexAccounts: () => ({}),
      refreshCodexAccount: () => ({}),
      refreshCodexUsage: () => ({}),
      resetCodexAccount: () => ({}),
      resetCodexCredits: () => ({}),
      setCodexAccountDisabled: () => ({}),
      setCodexEnabled: () => ({}),
      startCodexLogin: () => ({}),
      finishCodexLogin: () => ({}),
      deleteCodexAccount: () => ({}),
    },
    '@tanstack/react-query': {
      useQuery: options => {
        if (!options.enabled) return {}
        // 替身只执行一次 queryFn，并记录重试配置供断言
        const data = options.queryFn?.()
        calls.push({ queryKey: options.queryKey, retry: options.retry, data })
        return { data }
      },
      useMutation: options => options,
      useQueryClient: () => ({ invalidateQueries: () => {} }),
    },
  }
  const hooks = {}
  new Function('require', 'exports', outputText)(id => dependencies[id], hooks)
  return { hooks, calls }
}

test('测试连接按账号查询模型，关闭弹窗时不发请求且不重试', () => {
  const { hooks, calls } = loadHooks()
  assert.deepEqual(hooks.useCodexAccountSupportedModels(null), {})
  assert.equal(calls.length, 0)

  hooks.useCodexAccountSupportedModels(7)
  assert.deepEqual(calls[0].queryKey, ['codexAccountModels', 7])
  assert.equal(calls[0].retry, false)
  assert.equal(calls[0].data.data[0].id, 'gpt-7')

  // 不同账号的缓存互相隔离
  hooks.useCodexAccountSupportedModels(8)
  assert.deepEqual(calls[1].queryKey, ['codexAccountModels', 8])
})

test('测试连接把所选模型与中止信号透传给接口', () => {
  const { hooks } = loadHooks()
  const mutation = hooks.useTestCodexAccount()
  const signal = new AbortController().signal
  const result = mutation.mutationFn({ id: 7, model: 'gpt-5.5', signal })
  assert.equal(result.data.id, 7)
  assert.equal(result.data.model, 'gpt-5.5')
  assert.equal(result.data.signal, signal)
})

test('Codex 测试连接 i18n 移除旧结果文案', () => {
  const zh = JSON.parse(readFileSync(new URL('../src/i18n/locales/zh.json', import.meta.url), 'utf8'))
  const en = JSON.parse(readFileSync(new URL('../src/i18n/locales/en.json', import.meta.url), 'utf8'))
  for (const key of ['testing', 'testOk', 'testFailed']) {
    assert.equal(zh.codex[key], undefined)
    assert.equal(en.codex[key], undefined)
  }
  for (const key of ['testDesc', 'testConnection', 'testConnectionModelLabel', 'testConnectionStart',
    'testConnectionRunning', 'testConnectionWaiting', 'testConnectionIdle', 'testConnectionSuccess',
    'testConnectionFailed', 'testConnectionCancel', 'testConnectionDuration']) {
    assert.ok((key in zh.codex) || (key in zh.credentials), `missing zh ${key}`)
    assert.ok((key in en.codex) || (key in en.credentials), `missing en ${key}`)
  }
})
