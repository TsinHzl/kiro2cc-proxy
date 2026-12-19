// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { setImmediate as nextTurn } from 'node:timers/promises'
import { MutationObserver, QueryClient } from '@tanstack/react-query'
import ts from 'typescript'

const source = readFileSync(new URL('../src/hooks/use-credentials.ts', import.meta.url), 'utf8')
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
})

// 加载生产 hook 配置；保留真实 Query 引擎，只替换 hook 入口和网络边界。
function loadHooks(client, save) {
  const module = { exports: {} }
  const dependencies = {
    '@tanstack/react-query': {
      useQueryClient: () => client,
      useMutation: (options) => options,
    },
    '@/api/credentials': { updateUiPreferences: save },
    '@/api/codex': {},
  }
  new Function('require', 'exports', 'module', outputText)(
    (id) => {
      if (!(id in dependencies)) throw new Error(`Unexpected import: ${id}`)
      return dependencies[id]
    },
    module.exports,
    module,
  )
  return module.exports
}

const scenarios = [
  {
    name: '连续点击同一侧栏后，旧请求不能覆盖最后一次展开',
    separate: false,
    first: { adminSidebarCollapsed: true },
    last: { adminSidebarCollapsed: false },
    expected: { adminSidebarCollapsed: false, chatSidebarOpen: true },
  },
  {
    name: '不同 hook 实例保存同一偏好时仍保持点击顺序',
    separate: true,
    first: { adminSidebarCollapsed: true },
    last: { adminSidebarCollapsed: false },
    expected: { adminSidebarCollapsed: false, chatSidebarOpen: true },
  },
  {
    name: '主侧栏和对话侧栏共享队列且保留各自的最新偏好',
    separate: true,
    first: { adminSidebarCollapsed: true },
    last: { chatSidebarOpen: false },
    expected: { adminSidebarCollapsed: true, chatSidebarOpen: false },
  },
  {
    name: '前一次保存失败不能阻塞或回滚后续成功的点击',
    separate: false,
    failFirst: true,
    first: { adminSidebarCollapsed: true },
    last: { adminSidebarCollapsed: false },
    expected: { adminSidebarCollapsed: false, chatSidebarOpen: true },
  },
]

for (const scenario of scenarios) {
  test(scenario.name, async (t) => {
    const client = new QueryClient({
      defaultOptions: {
        queries: { gcTime: Infinity },
        mutations: { retry: false, gcTime: Infinity },
      },
    })
    t.after(() => client.clear())

    let server = { adminSidebarCollapsed: false, chatSidebarOpen: true }
    let started = 0
    let release
    const gate = new Promise((resolve) => { release = resolve })
    t.after(() => release())
    const failure = new Error('保存失败')
    const hooks = loadHooks(client, async (payload) => {
      if (++started === 1) {
        await gate
        if (scenario.failFirst) throw failure
      }
      server = { ...server, ...payload }
      return { ...server }
    })
    const key = hooks.UI_PREFERENCES_KEY
    client.setQueryData(key, server)
    const firstObserver = new MutationObserver(client, hooks.useUpdateUiPreferences())
    const lastObserver = scenario.separate
      ? new MutationObserver(client, hooks.useUpdateUiPreferences())
      : firstObserver

    const first = firstObserver.mutate(scenario.first)
    const firstResult = first.then(() => null, (error) => error)
    await nextTurn()
    const last = lastObserver.mutate(scenario.last)
    await nextTurn()
    const startedBeforeRelease = started
    const optimistic = client.getQueryData(key)
    release()
    const [firstError] = await Promise.all([firstResult, last])

    assert.deepEqual(client.getQueryData(key), scenario.expected, '最终缓存应保留最新点击')
    assert.deepEqual(server, scenario.expected, '最终服务端状态应保留最新点击')
    assert.deepEqual(optimistic, scenario.expected, '排队期间仍应立即更新界面状态')
    assert.equal(startedBeforeRelease, 1, '前一个保存完成前不能发出下一个请求')
    assert.equal(started, 2)
    assert.equal(firstError, scenario.failFirst ? failure : null)
  })
}
