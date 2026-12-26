// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import test from 'node:test'

// account-state 的语言格式化依赖浏览器，导入用的 provider 归一化与语言无关。
registerHooks({
  resolve(specifier, context, nextResolve) {
    return nextResolve(specifier === '@/lib/locale'
      ? 'data:text/javascript,export function localeTag(){return "zh-CN"}'
      : specifier, context)
  },
})

const { importBatch, parseCredentials, splitCorrections, verifyAccount } = await import('../src/lib/batch-import.ts')

function kam(...tokens) {
  const accounts = tokens.map(refreshToken => ({ credentials: { refreshToken, authMethod: 'social' } }))
  return { inputs: parseCredentials({ accounts }), indices: [], retained: [] }
}

function api() {
  const calls = { created: [], checked: [], enabled: [] }
  const actions = {
    t: (key, options) => options?.message ?? key,
    async addCredential({ refreshToken, disabled }) {
      calls.created.push([refreshToken, disabled])
      return { success: true, credentialId: 40 + calls.created.length }
    },
    async getBalance(id) {
      calls.checked.push(id)
      return { id, currentUsage: 5, usageLimit: 100 }
    },
    async setDisabled({ id, disabled }) {
      calls.enabled.push([id, disabled])
      return { success: true }
    },
  }
  return { calls, actions, run: batch => importBatch(batch, [], actions, () => {}) }
}

const rejection = { response: { status: 400, data: { error: { type: 'invalid_request', message: 'invalid' } } } }

test('创建已提交但响应丢失：同批重复项和修正批次均不能再次创建该账号', async () => {
  const { actions, calls, run } = api()
  const create = actions.addCredential
  actions.addCredential = async request => {
    await create(request)
    throw new Error('connection reset')
  }
  const rows = await run(kam('lost', ' lost ', ' '))
  assert.deepEqual(rows.map(r => r.status), ['creation_unknown', 'duplicate', 'failed'])
  assert.equal('input' in rows[0], false)
  const correction = splitCorrections(rows)
  assert.deepEqual(correction.indices, [3])
  assert.deepEqual(correction.inputs.map(r => r.refreshToken), [' '])
  correction.inputs[0].refreshToken = 'lost'
  const second = await run(correction)
  assert.deepEqual(second.map(r => r.status), ['creation_unknown', 'duplicate', 'duplicate'])
  assert.deepEqual(calls, { created: [['lost', true]], checked: [], enabled: [] })
})

test('超时、网关错误、非业务拒绝和缺少有效 ID 均不能修正或验活', async () => {
  for (const outcome of [
    new Error('timeout'),
    { response: { status: 502, data: { error: { type: 'invalid_request' } } } },
    { response: { status: 400, data: '<html>proxy</html>' } },
    undefined, { success: true }, { success: false, credentialId: 41 },
    ...[0, -1, 1.5, '42', Number.MAX_SAFE_INTEGER + 1].map(credentialId => ({ success: true, credentialId })),
  ]) {
    const { actions, calls, run } = api()
    actions.addCredential = async () => {
      if (outcome instanceof Error || outcome?.response) throw outcome
      return outcome
    }
    const rows = await run(kam('unknown'))
    assert.equal(rows[0].status, 'creation_unknown')
    assert.deepEqual(splitCorrections(rows).inputs, [])
    assert.deepEqual(calls.checked, [])
    assert.deepEqual(calls.enabled, [])
  }
})

test('本地校验失败和管理端明确拒绝可以修正，创建未知的记录保留原序号', async () => {
  const { actions, run } = api()
  const batch = kam('rejected', 'unknown', 'incomplete')
  batch.inputs[2].authMethod = 'idc'
  actions.addCredential = async req => {
    if (req.refreshToken === 'rejected') throw rejection
    throw new Error('timeout')
  }
  const rows = await run(batch)
  assert.deepEqual(rows.map(r => r.status), ['failed', 'creation_unknown', 'failed'])
  const correction = splitCorrections(rows)
  assert.deepEqual(correction.indices, [1, 3])
  assert.deepEqual(correction.inputs.map(r => r.refreshToken), ['rejected', 'incomplete'])
  assert.deepEqual(correction.retained, [rows[1]])
  const fixed = await api().run({ ...correction, inputs: kam('fixed1', 'fixed3').inputs })
  assert.deepEqual(fixed.map(r => [r.index, r.status]), [[1, 'verified'], [2, 'creation_unknown'], [3, 'verified']])
})

test('重验和启用成功后不带旧错误，不重复调用创建接口', async () => {
  const { actions, calls, run } = api()
  const check = actions.getBalance
  actions.getBalance = async id => {
    await check(id)
    throw new Error('old quota error')
  }
  const [row] = await run(kam('retry'))
  assert.equal(row.status, 'added_unverified')
  assert.equal(row.error, 'old quota error')
  actions.getBalance = check
  const verified = await verifyAccount(row, actions)
  assert.equal(verified.status, 'verified')
  assert.equal(verified.error, undefined)
  assert.deepEqual(calls, { created: [['retry', true]], checked: [41, 41], enabled: [[41, false]] })
})

test('修正 A 并再次提交后 B 仍按原 ID 重验，且启用失败时不保留旧的额度错误', async () => {
  const { actions, calls, run } = api()
  const create = actions.addCredential
  const check = actions.getBalance
  actions.addCredential = async request => {
    if (request.refreshToken === 'A') throw rejection
    return create(request)
  }
  actions.getBalance = async id => {
    await check(id)
    throw new Error('quota')
  }
  const correction = splitCorrections(await run(kam('A', 'B')))
  assert.deepEqual(correction.inputs.map(r => r.refreshToken), ['A'])
  assert.equal(correction.retained[0].credentialId, 41)
  correction.inputs[0].refreshToken = 'fixed'
  actions.getBalance = check
  const [a, b] = await run(correction)
  assert.equal(a.status, 'verified')
  assert.equal(b.status, 'added_unverified')
  assert.equal(b.index, 2)
  actions.setDisabled = async () => { throw new Error('enable') }
  const result = await verifyAccount(b, actions)
  assert.equal(result.credentialId, 41)
  assert.equal(result.status, 'activation_unknown')
  assert.equal(result.error, 'enable')
  assert.deepEqual(calls.created, [['B', true], ['fixed', true]])
  assert.deepEqual(calls.checked, [41, 42, 41])
  assert.deepEqual(splitCorrections([a, result]).inputs, [])
})

test('KAM 空白、缺失和非字符串令牌保留原始序号，逐条报错，其他记录继续导入', async () => {
  const { calls, run } = api()
  const rows = await run(kam('  ', ' valid ', undefined, 123, ''))
  assert.deepEqual(rows.map(r => [r.index, r.status]), [
    [1, 'failed'], [2, 'verified'], [3, 'failed'], [4, 'failed'], [5, 'failed'],
  ])
  assert.deepEqual(calls.created, [['valid', true]])
  assert.equal(rows[0].error, 'credentials.emptyRefreshToken')
  const correction = splitCorrections(rows)
  assert.deepEqual(correction.indices, [1, 3, 4, 5])
  assert.equal(correction.inputs.length, 4)
})

test('修正记录数量变化时不提交、不丢失失败项或改写原始序号', async () => {
  const { calls, run } = api()
  const correction = splitCorrections(await run(kam('', 'ok', ' ')))
  for (const tokens of [['one'], ['one', 'two', 'three']]) {
    assert.equal(await run({ ...correction, inputs: kam(...tokens).inputs }), null)
  }
  assert.deepEqual(calls.created, [['ok', true]])
  assert.deepEqual(correction.indices, [1, 3])
  const rows = await run({ ...correction, inputs: kam('one', 'three').inputs })
  assert.deepEqual(rows.map(r => [r.index, r.credentialId]), [[1, 42], [2, 41], [3, 43]])
})

test('异常的 200 响应不会误启用或误报成功，重验继续复用原 ID', async () => {
  const { actions, calls, run } = api()
  actions.getBalance = async () => ({})
  const [row] = await run(kam('invalid'))
  assert.equal(row.status, 'added_unverified')
  for (const value of [
    '<html>', null, { id: 41, currentUsage: 1 }, { id: 41, currentUsage: '0', usageLimit: 10 },
    { currentUsage: 0, usageLimit: 10 }, { id: 42, currentUsage: 0, usageLimit: 10 },
  ]) {
    actions.getBalance = async () => value
    assert.equal((await verifyAccount(row, actions)).status, 'added_unverified')
  }
  assert.deepEqual(calls.enabled, [])
  actions.getBalance = async id => ({ id, currentUsage: 0, usageLimit: 0 })
  for (const value of [{ success: false }, {}, '<html>']) {
    actions.setDisabled = async () => value
    const result = await verifyAccount(row, actions)
    assert.equal(result.status, 'activation_unknown')
    assert.equal(result.credentialId, 41)
    assert.equal(result.error, 'credentials.invalidActivation')
  }
  assert.equal(calls.created.length, 1)
})

test('无效优先级允许原位修正，只有合法边界值能发起创建', async () => {
  const { calls, run } = api()
  const inputs = parseCredentials([-1, 1.5, '1', null, 2 ** 32, 0, 0xffff_ffff].map(
    (priority, i) => ({ refreshToken: `entry-${i}`, priority }),
  ))
  const rows = await run({ inputs, indices: [], retained: [] })
  assert.deepEqual(splitCorrections(rows).indices, [1, 2, 3, 4, 5])
  assert.deepEqual(calls.created, [['entry-5', true], ['entry-6', true]])
})

test('批量本地失败保留序号，合并进度并让出事件循环', async () => {
  const { actions } = api()
  const inputs = parseCredentials(Array(4096).fill(null))
  const progress = []
  let yielded = false
  const timer = setTimeout(() => { yielded = true }, 0)
  const rows = await importBatch({ inputs, indices: [], retained: [] }, [], actions,
    (_, completed) => progress.push(completed))
  clearTimeout(timer)
  assert.equal(progress[0], 0)
  assert.equal(progress.at(-1), inputs.length)
  assert.ok(progress.length < inputs.length / 2)
  assert.ok(yielded)
  assert.equal(rows.length, inputs.length)
  assert.ok(rows.every((row, i) => row.index === i + 1 && row.status === 'failed'))
})
