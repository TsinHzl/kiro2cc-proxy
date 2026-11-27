// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'

const { readMathBlock } = await import('../src/components/playground/math-syntax.ts')

test('单行 $$ 公式整行识别，含 \\$、\\text 中文与 \\boxed', () => {
  const line = '$$\\$10 \\div \\$0.001312 \\approx \\boxed{7,622 \\text{ 次}}$$'
  assert.deepEqual(readMathBlock(['前文', line, '后文'], 1), {
    tex: '\\$10 \\div \\$0.001312 \\approx \\boxed{7,622 \\text{ 次}}',
    next: 2,
  })
})

test('多行 $$ 与 \\[ \\] 公式合并为一块', () => {
  assert.deepEqual(readMathBlock(['$$', 'a = b', '$$'], 0), { tex: 'a = b', next: 3 })
  assert.deepEqual(readMathBlock(['\\[', 'x^2', '\\]'], 0), { tex: 'x^2', next: 3 })
  assert.deepEqual(readMathBlock(['\\[ x \\]'], 0), { tex: 'x', next: 1 })
})

test('以转义美元收尾的公式不被 \\$ 截断', () => {
  assert.deepEqual(readMathBlock(['$$成本 = 5\\$$$'], 0), { tex: '成本 = 5\\$', next: 1 })
  assert.deepEqual(readMathBlock(['\\[ a\\\\ \\]'], 0), { tex: 'a\\\\', next: 1 })
})

test('扫描遇到围栏代码块即放弃，不把代码块吞进公式', () => {
  assert.equal(readMathBlock(['$$', '```bash', 'echo $$', '```'], 0), null)
  assert.equal(readMathBlock(['\\[', '  ```', 'x \\]'], 0), null)
})

test('未闭合、含空行、闭合后带正文、非公式行都返回 null', () => {
  assert.equal(readMathBlock(['$$ a = b'], 0), null)
  assert.equal(readMathBlock(['$$', 'a', '', 'b', '$$'], 0), null)
  assert.equal(readMathBlock(['$$x$$ 其中 x 为次数'], 0), null)
  assert.equal(readMathBlock(['成本 $0.01 ~ $0.02'], 0), null)
  assert.equal(readMathBlock(['$$$$'], 0), null)
})
