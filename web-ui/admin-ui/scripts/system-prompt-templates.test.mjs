import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

function templates(lang) {
  const file = new URL(`../src/i18n/locales/${lang}.json`, import.meta.url)
  return JSON.parse(readFileSync(file, 'utf8')).prompts.templates
}

test('中英文各提供十套可直接保存的独立模板', () => {
  const zh = templates('zh')
  const en = templates('en')
  assert.ok(zh && en, '缺少模板词典')
  assert.deepEqual(Object.keys(zh), Object.keys(en))
  for (const items of [zh, en]) {
    const presets = Object.values(items)
    assert.equal(presets.length, 10)
    for (const field of ['name', 'text']) {
      const values = presets.map(item => item[field].trim())
      assert.ok(values.every(Boolean))
      assert.equal(new Set(values).size, 10)
    }
  }
})
