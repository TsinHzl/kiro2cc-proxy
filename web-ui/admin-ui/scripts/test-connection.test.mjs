// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'

const { parseTestConnectionBlock } = await import('../src/lib/test-connection.ts')

test('解析 delta 事件并保留增量文本中的换行与空格', () => {
  const event = parseTestConnectionBlock('event: delta\ndata: {"text":"a\\nb  c"}')
  assert.deepEqual(event, { event: 'delta', text: 'a\nb  c' })
})

test('解析 done 事件的统计字段（后端 camelCase）', () => {
  const event = parseTestConnectionBlock(
    'event: done\ndata: {"durationMs":1234,"firstTokenMs":321,"credits":0.25,"ok":true}'
  )
  assert.equal(event.event, 'done')
  assert.equal(event.durationMs, 1234)
  assert.equal(event.firstTokenMs, 321)
  assert.equal(event.credits, 0.25)
  assert.equal(event.ok, true)
})

test('keep-alive 注释与非 JSON 数据返回 null，不抛错', () => {
  assert.equal(parseTestConnectionBlock(': keep-alive'), null)
  assert.equal(parseTestConnectionBlock('event: delta\ndata: not-json'), null)
})

test('多行 data 按 SSE 规范拼接后再解析', () => {
  const event = parseTestConnectionBlock('event: error\ndata: {"text":\ndata: "boom"}')
  assert.deepEqual(event, { event: 'error', text: 'boom' })
})
