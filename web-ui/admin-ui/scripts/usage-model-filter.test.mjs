// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import ts from 'typescript'

const source = readFileSync(new URL('../src/hooks/use-credentials.ts', import.meta.url), 'utf8')
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
})

function loadUsageHooks() {
  const calls = []
  const dependencies = {
    '@/api/credentials': {
      getDailyUsage: filter => ({ data: [], filter }),
      getDailyUsageRecords: (date, page, pageSize, filter) => ({ data: { records: [], total: 0, page, pageSize, totalPages: 0 }, filter }),
      getUsageRecordsByRange: (from, to, page, pageSize, filter) => ({ data: { records: [], total: 0, page, pageSize, totalPages: 0 }, filter }),
      getUsageByModel: (from, to, filter) => ({ data: [], filter }),
      getUsageModels: (from, to, filter) => ({ data: [], filter }),
      getUsageIps: (from, to, filter) => ({ data: [], filter }),
      getCredentialUsageRecords: (id, page, pageSize, model) => ({ data: { records: [], total: 0, page, pageSize, totalPages: 0 }, model }),
      getCredentialUsageSummary: (id, model) => ({ data: {}, model }),
      getCredentialTodaySummary: (id, model) => ({ data: {}, model }),
    },
    '@tanstack/react-query': {
      useQuery: options => {
        calls.push({ queryKey: options.queryKey, data: options.queryFn?.() })
        return { data: options.queryFn?.() }
      },
    },
  }
  const hooks = {}
  new Function('require', 'exports', outputText)(id => dependencies[id], hooks)
  return { hooks, calls }
}

test('IP 区分用量查询缓存，IP 和模型选项只排除自身条件', () => {
  const { hooks, calls } = loadUsageHooks()
  const ip = '2001:db8::1'
  const filter = { apiKeyId: 1, credentialId: 7, model: 'first', source: 'kiro', ip }
  const date = '2026-10-02'
  hooks.useDailyUsage({ ip })
  hooks.useDailyUsageRecords(date, 1, 100, filter)
  hooks.useUsageRecordsByRange(date, date, 1, 100, filter)
  hooks.useUsageByModel(date, date, filter)
  hooks.useUsageModels(date, date, filter)
  for (const call of calls) {
    assert.ok(call.queryKey.includes(ip))
    assert.equal(call.data.filter.ip, ip)
  }
  assert.equal(calls[4].data.filter.model, undefined)
  hooks.useUsageIps(date, date, filter)
  assert.deepEqual(calls[5].data.filter, { apiKeyId: 1, credentialId: 7, model: 'first', source: 'kiro' })
  assert.ok(!calls[5].queryKey.includes(ip))
})

test('模型筛选写入日志查询参数与 key，模型列表请求不携带 model', () => {
  const { hooks, calls } = loadUsageHooks()
  const filter = { apiKeyId: 1, credentialId: 7, model: 'claude-opus-4.6' }

  hooks.useDailyUsage(filter)
  hooks.useDailyUsageRecords('2026-10-02', 1, 100, filter)
  hooks.useUsageRecordsByRange('2026-10-02', '2026-10-02', 1, 100, filter)
  hooks.useUsageByModel('2026-10-02', '2026-10-02', filter)
  hooks.useUsageModels('2026-10-02', '2026-10-02', filter)

  assert.deepEqual(calls[0].queryKey, ['dailyUsage', 1, 7, 'claude-opus-4.6', null, null])
  assert.equal(calls[0].data.filter.model, 'claude-opus-4.6')
  assert.deepEqual(calls[1].queryKey, ['dailyUsageRecords', '2026-10-02', 1, 100, 1, 7, 'claude-opus-4.6', null, null])
  assert.equal(calls[1].data.filter.model, 'claude-opus-4.6')
  assert.deepEqual(calls[2].queryKey, ['usageRecordsByRange', '2026-10-02', '2026-10-02', 1, 100, 1, 7, 'claude-opus-4.6', null, null])
  assert.equal(calls[2].data.filter.model, 'claude-opus-4.6')
  assert.deepEqual(calls[3].queryKey, ['usageByModel', '2026-10-02', '2026-10-02', 1, 7, 'claude-opus-4.6', null, null])
  assert.equal(calls[3].data.filter.model, 'claude-opus-4.6')
  assert.deepEqual(calls[4].queryKey, ['usageModels', '2026-10-02', '2026-10-02', 1, 7, null, null])
  assert.deepEqual(calls[4].data.filter, { apiKeyId: 1, credentialId: 7, source: null, ip: null })
})

test('来源筛选写入查询 key 并传递 source 参数', () => {
  const { hooks, calls } = loadUsageHooks()
  const filter = { source: 'kiro' }

  hooks.useDailyUsage(filter)
  hooks.useDailyUsageRecords('2026-10-02', 1, 100, filter)
  hooks.useUsageByModel('2026-10-02', '2026-10-02', filter)
  hooks.useUsageModels('2026-10-02', '2026-10-02', filter)

  assert.deepEqual(calls[0].queryKey, ['dailyUsage', null, null, null, 'kiro', null])
  assert.equal(calls[0].data.filter.source, 'kiro')
  assert.deepEqual(calls[1].queryKey, ['dailyUsageRecords', '2026-10-02', 1, 100, null, null, null, 'kiro', null])
  assert.equal(calls[1].data.filter.source, 'kiro')
  assert.deepEqual(calls[2].queryKey, ['usageByModel', '2026-10-02', '2026-10-02', null, null, null, 'kiro', null])
  assert.equal(calls[2].data.filter.source, 'kiro')
  assert.deepEqual(calls[3].queryKey, ['usageModels', '2026-10-02', '2026-10-02', null, null, 'kiro', null])
  assert.equal(calls[3].data.filter.source, 'kiro')
})

test('账号详情用量查询写入模型筛选参数与 key，未选模型时为 null', () => {
  const { hooks, calls } = loadUsageHooks()

  hooks.useCredentialUsageRecords(7, 1, 100, 'claude-opus-4.6')
  hooks.useCredentialUsageSummary(7, true, 'claude-opus-4.6')
  hooks.useCredentialTodaySummary(7, true, 'claude-opus-4.6')
  hooks.useCredentialUsageRecords(7, 1, 100, null)

  assert.deepEqual(calls[0].queryKey, ['credentialUsageRecords', 7, 1, 100, 'claude-opus-4.6'])
  assert.equal(calls[0].data.model, 'claude-opus-4.6')
  assert.deepEqual(calls[1].queryKey, ['credentialUsageSummary', 7, 'claude-opus-4.6'])
  assert.equal(calls[1].data.model, 'claude-opus-4.6')
  assert.deepEqual(calls[2].queryKey, ['credentialTodaySummary', 7, 'claude-opus-4.6'])
  assert.equal(calls[2].data.model, 'claude-opus-4.6')
  assert.deepEqual(calls[3].queryKey, ['credentialUsageRecords', 7, 1, 100, null])
  assert.equal(calls[3].data.model, null)
})
