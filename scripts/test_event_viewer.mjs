// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { runInNewContext } from 'node:vm'

const html = readFileSync(new URL('../tools/event-viewer.html', import.meta.url), 'utf8')
const scripts = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)]
assert.equal(scripts.length, 1)
const viewer = { TextDecoder }
runInNewContext(scripts[0][1], viewer)

const text = `<b>"&'probe</b>`
const escaped = '&lt;b&gt;&quot;&amp;&#39;probe&lt;/b&gt;'

function render(payload, fields = {}) {
  const bytes = new TextEncoder().encode(payload)
  return viewer.renderMessage({
    messageType: 'event',
    eventType: 'assistantResponseEvent',
    payload: bytes,
    headers: [],
    totalLength: bytes.length + 16,
    preludeCrc: { valid: true },
    messageCrc: { valid: true },
    ...fields,
  }, 0)
}

test('JSON 字符串转义 HTML 特殊字符', () => {
  assert.equal(viewer.formatJson(text), `<span class="json-string">"${escaped}"</span>`)
})

test('JSON 键转义 HTML 并保留原有引号反斜杠', () => {
  const key = '&lt;b&gt;\\&quot;&amp;&#39;probe&lt;/b&gt;'
  assert.ok(viewer.formatJson({ [text]: 'ok' }).includes(`<span class="json-key">"${key}"</span>`))
})

test('Hex ASCII 只作为文本展示', () => {
  const result = viewer.formatHexView(new TextEncoder().encode(text))
  assert.ok(result.includes(escaped))
  assert.ok(result.includes('3c 62 3e'))
  assert.ok(!result.includes('<b>'))
})

test('头名称、头值及消息和事件类型统一转义', () => {
  const result = render('{}', {
    messageType: text,
    eventType: text,
    headers: [
      { name: text, type: 'String', value: text },
      { name: 'number', type: 'Integer', value: 7 },
    ],
  })
  for (const className of ['header-name', 'header-value', 'message-type event', 'event-type']) {
    assert.ok(result.includes(`class="${className}">${escaped}</span>`), className)
  }
  assert.ok(result.includes('class="header-value">7</span>'))
})

test('Raw 与非 JSON 回退均转义原始正文', () => {
  const result = render(text)
  assert.ok(result.includes(`id="payload-json-0"><span style="color: #8b949e;">${escaped}</span>`))
  assert.ok(result.includes(`id="payload-raw-0" style="display: none;">${escaped}</div>`))
})

test('实体字面量保持原文而不是被浏览器解码', () => {
  const entity = '&lt;b&gt;'
  const expected = '&amp;lt;b&amp;gt;'
  assert.equal(viewer.formatJson(entity), `<span class="json-string">"${expected}"</span>`)
  const result = render(entity)
  assert.ok(result.includes(`id="payload-json-0"><span style="color: #8b949e;">${expected}</span>`))
  assert.ok(result.includes(`id="payload-raw-0" style="display: none;">${expected}</div>`))
})

test('保留空正文与假值 JSON 的现有回退分支', () => {
  for (const [payload, expected] of [
    ['', '(empty)'], ['0', '0'], ['false', 'false'], ['null', 'null'], ['""', '&quot;&quot;'],
  ]) {
    assert.ok(render(payload).includes(`id="payload-json-0"><span style="color: #8b949e;">${expected}</span>`))
  }
})

test('普通 JSON 仍使用既有语法高亮', () => {
  const result = render('{"content":"Hello"}')
  assert.ok(result.includes('<span class="json-key">"content"</span>'))
  assert.ok(result.includes('<span class="json-string">"Hello"</span>'))
})
