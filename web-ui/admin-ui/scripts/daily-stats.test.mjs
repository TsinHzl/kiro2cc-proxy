// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

const zh = JSON.parse(readFileSync(new URL('../src/i18n/locales/zh.json', import.meta.url), 'utf8'))
const en = JSON.parse(readFileSync(new URL('../src/i18n/locales/en.json', import.meta.url), 'utf8'))

test('dailyStats i18n 文案在中英文词典中保持键对齐且非空', () => {
  const zhKeys = Object.keys(zh.dailyStats ?? {}).sort()
  const enKeys = Object.keys(en.dailyStats ?? {}).sort()
  assert.deepEqual(zhKeys, enKeys)
  assert.ok(zhKeys.length > 0)
  for (const key of zhKeys) {
    assert.equal(typeof zh.dailyStats[key], 'string')
    assert.ok(zh.dailyStats[key].trim().length > 0, `empty zh.dailyStats.${key}`)
    assert.equal(typeof en.dailyStats[key], 'string')
    assert.ok(en.dailyStats[key].trim().length > 0, `empty en.dailyStats.${key}`)
  }
})

test('dailyStats.rangeDaysShort 正确支持 {{days}} 占位符与紧凑英文缩写', () => {
  for (const days of [7, 14, 30]) {
    assert.equal(zh.dailyStats.rangeDaysShort.replace('{{days}}', String(days)), `${days} 天`)
    assert.equal(en.dailyStats.rangeDaysShort.replace('{{days}}', String(days)), `${days}d`)
  }
})
