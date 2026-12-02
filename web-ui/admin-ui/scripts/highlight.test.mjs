// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'

const { escapeHtml, highlightCode } = await import('../src/components/playground/highlight.ts')

test('纯文本回退转义 & < >，杜绝 innerHTML 注入', () => {
  assert.equal(escapeHtml('<img src=x onerror=alert(1)>'), '&lt;img src=x onerror=alert(1)&gt;')
  assert.equal(escapeHtml('a & b'), 'a &amp; b')
})

test('未知语言、未注册别名返回 null 交给纯文本回退', () => {
  assert.equal(highlightCode('no-such-lang', 'x'), null)
  assert.equal(highlightCode('brainfuck', '+++'), null)
})

test('空内容与纯空白内容返回 null', () => {
  assert.equal(highlightCode('ts', ''), null)
  assert.equal(highlightCode('ts', '   \n  '), null)
})

test('别名与白名单命中时返回带 hljs 语义类的高亮 HTML', () => {
  assert.match(highlightCode('ts', 'const a = 1') ?? '', /hljs-keyword/)
  assert.match(highlightCode('rs', 'fn main() {}') ?? '', /hljs-keyword/)
  assert.match(highlightCode('typescript', 'const a = 1') ?? '', /hljs-keyword/)
})

test('高亮输出不保留原始尖括号标签，转义后不构成注入', () => {
  const html = highlightCode('ts', 'const s = "<script>alert(1)</script>"') ?? ''
  assert.ok(!html.includes('<script>'))
  assert.ok(html.includes('&lt;script&gt;'))
})

test('未标注语言时自动探测，简单代码亦能识别并对关键词着色', () => {
  const html = highlightCode('', 'const a = 1\nconst b = 2\nfunction f() { return a + b }')
  assert.match(html ?? '', /hljs-keyword/)
})