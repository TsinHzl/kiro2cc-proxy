// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'
import { pairKiroFiles, suggestCommaFix, toIdcCredential } from '../src/lib/kiro-import.ts'

const hash = 'ab'.repeat(20)
const login = {
  name: 'kiro-auth-token.json',
  data: {
    authMethod: 'IdC', provider: 'Enterprise', region: 'us-east-1',
    clientIdHash: hash, refreshToken: 'example-refresh', accessToken: 'unused',
  },
}
const client = {
  name: hash + '.json',
  data: { clientId: 'example-id', clientSecret: 'example-secret', expiresAt: 'unused' },
}
const wrong = { ...client, name: 'cd'.repeat(20) + '.json' }

test('两种顺序都只合并同名注册文件，不带入缓存中的其他字段', () => {
  const expected = {
    authMethod: 'idc', provider: 'Enterprise', refreshToken: 'example-refresh',
    authRegion: 'us-east-1', apiRegion: undefined, profileArn: undefined,
    clientId: 'example-id', clientSecret: 'example-secret',
  }
  for (const pair of [[login, client], [client, login]]) {
    const result = pairKiroFiles(pair)
    assert.equal(result.issue, undefined)
    assert.deepEqual(toIdcCredential(result.files), expected)
    const pending = pairKiroFiles([pair[0]]).files
    assert.equal(toIdcCredential(pending), undefined)
    assert.deepEqual(pairKiroFiles([pair[1]], pending), result)
  }
})

test('文件名不匹配时只保留登录文件，补选正确文件即可继续', () => {
  const { issue, files } = pairKiroFiles([wrong, login])
  assert.equal(issue, 'mismatch')
  assert.ok(files.token)
  assert.equal(files.client, undefined)
  assert.equal(toIdcCredential(files), undefined)
  assert.equal(toIdcCredential({ ...files, client: { ...wrong.data, name: wrong.name } }), undefined)
  assert.deepEqual(pairKiroFiles([client], files), pairKiroFiles([client, login]))
})

test('不接受缺少关键字段、非法哈希以及重命名的客户端文件', () => {
  for (const patch of [{ clientIdHash: '../secret' }, { clientIdHash: null }, { refreshToken: ' ' }]) {
    const bad = { ...login, data: { ...login.data, ...patch } }
    assert.equal(pairKiroFiles([bad]).issue, 'invalidToken')
  }
  const pending = pairKiroFiles([login]).files
  for (const bad of [{ ...client, name: 'renamed.json' }, { ...client, data: { clientId: 'a' } }, { ...client, data: {} }]) {
    assert.deepEqual(pairKiroFiles([bad], pending), { files: pending, issue: 'invalidClient' })
  }
})

test('禁止跨账号拼接或混入其他记录', () => {
  assert.equal(pairKiroFiles([login, login, client]).issue, 'multiple')
  assert.equal(pairKiroFiles([login, client, wrong]).issue, 'multiple')
  assert.equal(pairKiroFiles([login, { name: 'kam.json', data: { accounts: [] } }]).issue, 'mixed')
})

test('同批选中一个无效文件，另一份有效文件仍可用于补选', () => {
  const bad = { ...client, data: {} }
  for (const pair of [[bad, login], [login, bad]]) {
    const { files, issue } = pairKiroFiles(pair)
    assert.equal(issue, 'invalidClient')
    assert.deepEqual(files, pairKiroFiles([login]).files)
    assert.deepEqual(pairKiroFiles([client], files), pairKiroFiles([login, client]))
  }
  const { files } = pairKiroFiles([client, { ...login, data: {} }])
  assert.deepEqual(files, pairKiroFiles([client]).files)
})

test('只建议修复单个尾逗号，不改动合法字符串或猜测其他错误', () => {
  const input = '{\n  "refreshToken": "example",\n}'
  assert.deepEqual(suggestCommaFix(input), { line: 2, corrected: input.replace(',', '') })
  assert.equal(suggestCommaFix('[1,]')?.corrected, '[1]')
  for (const text of ['{"value":",}"}', '{"a":,}', '[1,,]', '[{"a":1,},]']) {
    assert.equal(suggestCommaFix(text), undefined)
  }
})

test('保留显式指定的 Profile ARN 和独立区域，客户端文件不能覆盖它们', () => {
  const fields = { authRegion: 'us-west-2', apiRegion: 'eu-central-1', profileArn: 'example-arn' }
  const { files } = pairKiroFiles([
    { ...login, data: { ...login.data, ...fields } },
    { ...client, data: { ...client.data, profileArn: 'other', region: 'other' } },
  ])
  const account = toIdcCredential(files)
  for (const [key, value] of Object.entries(fields)) assert.equal(account[key], value)
})

test('KAM、已合并的 IdC、Social 和外部 IdP 不进入配对流程', () => {
  for (const data of [
    { accounts: [{ credentials: login.data }] }, [{ credentials: login.data }],
    { ...login.data, ...client.data }, { authMethod: 'social', refreshToken: 'example' },
    { authMethod: 'external_idp', clientId: 'example-id', refreshToken: 'example' },
  ]) assert.equal(pairKiroFiles([{ name: login.name, data }]), null)
})

test('带空白令牌的扁平账号不会把普通多文件导入误判为混合配对', () => {
  const files = [
    { name: 'a.json', data: { ...client.data, authMethod: 'idc', refreshToken: ' ' } },
    { name: 'b.json', data: { refreshToken: 'example' } },
  ]
  assert.equal(pairKiroFiles(files), null)
})

test('未写 authMethod 时仍能识别 Social 和 External IdP，不按缓存文件名误判', () => {
  for (const fields of [
    { provider: 'Google' }, { provider: 'GitHub' },
    { clientId: 'public-client', issuerUrl: 'https://example.test/issuer' },
    { clientId: 'public-client', tokenEndpoint: 'https://example.test/token' },
  ]) {
    const data = { refreshToken: 'example', ...fields }
    assert.equal(pairKiroFiles([{ name: login.name, data }]), null)
    assert.equal(pairKiroFiles([{ name: '', data: { ...data, clientIdHash: hash } }]), null)
  }
  const implicitIdc = { ...login.data, authMethod: undefined }
  const pair = pairKiroFiles([{ name: login.name, data: implicitIdc }, client])
  assert.equal(toIdcCredential(pair.files).authMethod, 'idc')
})
