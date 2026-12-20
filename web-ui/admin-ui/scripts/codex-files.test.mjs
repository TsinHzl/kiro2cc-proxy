// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'
import { exceedsImportLimit, importInOrder, parseCodexFiles, validSelection } from '../src/lib/codex-files.ts'

const file = (name, text) => new File([text], name)

test('兼容 CPA 单对象、数组、AT-only 和多文件 TXT，保序去重', async () => {
  const files = [
    file('one.json', '{"type":"codex","refresh_token":"first","access_token":"ignored"}'),
    file('two.JSON', '[{"access_token":"second"},{"refresh_token":"first"}]'),
    file('rest.txt', 'first\r\n\nthird\n'),
  ]
  const { entries, duplicates } = await parseCodexFiles(files, 'refresh_token')
  assert.deepEqual(entries.map(e => [e.token, e.kind]), [
    ['first', 'refresh_token'], ['second', 'access_token'], ['third', 'refresh_token'],
  ])
  assert.equal(duplicates, 2)
  const access = await parseCodexFiles([file('at.txt', 'second')], 'access_token')
  assert.equal(access.entries[0].kind, 'access_token')
})

test('预览和回导限制含边界值', () => {
  const max = 2 * 1024 * 1024
  assert.equal(validSelection(Array(50).fill({ size: 1 })), true)
  assert.equal(validSelection(Array(51).fill({ size: 1 })), false)
  assert.equal(validSelection([{ size: max }, { size: 1 }]), false)
  assert.equal(exceedsImportLimit(1000, max), false)
  assert.equal(exceedsImportLimit(1001, 10), true)
  assert.equal(exceedsImportLimit(800, max + 1), true)
})

test('连续 AT 每 20 条一批，不跨 RT 重排；失败只保留位置和分类', async () => {
  const files = [
    file('a.txt', Array.from({ length: 21 }, (_, i) => `sample-${i}`).join('\n')),
    file('b.json', '[{"refresh_token":"refresh"},{"access_token":"last"}]'),
  ]
  const { entries } = await parseCodexFiles(files, 'access_token')
  const calls = []
  const report = await importInOrder(entries, async (kind, tokens) => {
    calls.push([kind, tokens.length])
    return tokens.map(token => ({ ok: token !== 'last', error: 'private detail' }))
  })
  assert.deepEqual(calls, [
    ['access_token', 20], ['access_token', 1], ['refresh_token', 1], ['access_token', 1],
  ])
  assert.equal(report.success, 22)
  assert.equal(report.fail, 1)
  assert.deepEqual(report.issues, [{ file: 'b.json', position: 2, reason: 'invalidAccess' }])
})

test('中断不把未提交或结果未知算作失败，保留 TXT 空行后的原行号', async () => {
  const { entries } = await parseCodexFiles([file('a.txt', 'one\n\ntwo\nthree')], 'refresh_token')
  const result = await importInOrder(entries, async (_, tokens) => {
    if (tokens[0] === 'two') throw new Error('private detail')
    return [{ ok: false, error: 'private detail' }]
  })
  assert.deepEqual(result, {
    success: 0, fail: 1, unknown: 1, notSent: 1,
    issues: [
      { file: 'a.txt', position: 1, reason: 'refreshFailed' },
      { file: 'a.txt', position: 3, reason: 'unknownResult' },
      { file: 'a.txt', position: 4, reason: 'notSent' },
    ],
  })
})

test('拒绝格式错误、非 Codex、类型冲突和超限文件', async () => {
  for (const files of [
    [file('a.json', '{')], [file('a.json', '[]')], [file('a.json', '{}')],
    [file('a.json', '{"type":"other","access_token":"x"}')],
    [file('a.txt', 'a b')], [file('a.csv', 'x')],
    [file('a.json', '{"access_token":"x"}'), file('a.txt', 'x')],
    [file('a.txt', 'x\n'.repeat(1001))],
    [file('a.txt', 'x'.repeat(2 * 1024 * 1024 + 1))],
    Array(51).fill(file('a.txt', 'x')),
  ]) {
    await assert.rejects(parseCodexFiles(files, 'refresh_token'))
  }
})
