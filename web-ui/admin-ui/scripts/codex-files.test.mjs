// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'
import { parseCodexFiles } from '../src/lib/codex-files.ts'

const file = (name, text) => new File([text], name)

test('兼容 CPA 单对象、数组、AT-only 和多文件 TXT，保序去重', async () => {
  const files = [
    file('one.json', '{"type":"codex","refresh_token":"first","access_token":"ignored"}'),
    file('two.JSON', '[{"access_token":"second"},{"refresh_token":"first"}]'),
    file('rest.txt', 'first\r\n\nthird\n'),
  ]
  const { entries, duplicates } = await parseCodexFiles(files, 'refresh_token')
  assert.deepEqual([...entries], [
    ['first', 'refresh_token'], ['second', 'access_token'], ['third', 'refresh_token'],
  ])
  assert.equal(duplicates, 2)
  const access = await parseCodexFiles([file('at.txt', 'second')], 'access_token')
  assert.equal(access.entries.get('second'), 'access_token')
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
