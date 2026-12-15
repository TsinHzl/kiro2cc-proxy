import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

function templates(lang) {
  const file = new URL(`../src/i18n/locales/${lang}.json`, import.meta.url)
  return JSON.parse(readFileSync(file, 'utf8')).prompts.templates
}

const STRUCTURE = {
  zh: ['适用场景：', '不适用场景：', '工作流程：', '输出要求：', '边界与检查：'],
  en: ['When to use:', 'When not to use:', 'Workflow:', 'Output:', 'Boundaries and checks:'],
}

test('中英文各提供十六套可直接保存的独立模板', () => {
  const zh = templates('zh')
  const en = templates('en')
  assert.ok(zh && en, '缺少模板词典')
  assert.deepEqual(Object.keys(zh), Object.keys(en))
  for (const items of [zh, en]) {
    const presets = Object.values(items)
    assert.equal(presets.length, 16)
    for (const field of ['name', 'text']) {
      const values = presets.map(item => item[field].trim())
      assert.ok(values.every(Boolean))
      assert.equal(new Set(values).size, 16)
    }
  }
})

test('每套模板统一包含适用/不适用场景、工作流程、输出要求与边界检查', () => {
  for (const lang of ['zh', 'en']) {
    for (const [id, item] of Object.entries(templates(lang))) {
      const lines = item.text.split('\n')
      const positions = STRUCTURE[lang].map(marker => lines.findIndex(line => line.startsWith(marker)))
      STRUCTURE[lang].forEach((marker, i) => {
        assert.ok(positions[i] >= 0, `${lang}.${id} 缺少「${marker}」`)
      })
      assert.ok(
        positions.every((pos, i) => i === 0 || pos > positions[i - 1]),
        `${lang}.${id} 五段顺序不符：${JSON.stringify(positions)}`,
      )
    }
  }
})
