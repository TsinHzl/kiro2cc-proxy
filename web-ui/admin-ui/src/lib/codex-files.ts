// Copyright (c) 2026 Harllan He. Licensed under MIT.
import type { CodexImportKind } from '@/types/codex'

const MAX_BYTES = 2 * 1024 * 1024
const MAX_FILES = 50
const MAX_ROWS = 1000
const MAX_TOKEN_LENGTH = 32768

function jsonToken(value: unknown): [CodexImportKind, string] {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid account')
  const record = value as Record<string, unknown>
  if (record.type != null && record.type !== 'codex') throw new Error('Invalid type')
  for (const key of ['refresh_token', 'access_token'] as const) {
    const token = record[key]
    if (token == null || token === '') continue
    if (typeof token !== 'string') throw new Error('Invalid token')
    if (token.trim()) return [key, token.trim()]
  }
  throw new Error('Missing token')
}

export async function parseCodexFiles(files: File[], txtKind: CodexImportKind) {
  if (!files.length || files.length > MAX_FILES ||
      files.reduce((size, f) => size + f.size, 0) > MAX_BYTES) {
    throw new Error('Invalid upload size')
  }
  const entries = new Map<string, CodexImportKind>()
  let rows = 0
  for (const file of files) {
    const text = (await file.text()).trim()
    if (!text || !/\.(json|txt)$/i.test(file.name)) throw new Error('Invalid file')
    const json = /\.json$/i.test(file.name)
    const parsed: unknown = json ? JSON.parse(text) : text.split(/\r?\n/)
    const values = Array.isArray(parsed) ? parsed : [parsed]
    if (!values.length) throw new Error('Empty file')
    for (const value of values) {
      if (!json && !value.trim()) continue
      if (++rows > MAX_ROWS) throw new Error('Too many accounts')
      const [kind, token] = json ? jsonToken(value) : [txtKind, value.trim()] as const
      if (token.length > MAX_TOKEN_LENGTH || !/^[\x21-\x7e]+$/.test(token)) {
        throw new Error('Invalid token')
      }
      if (entries.has(token) && entries.get(token) !== kind) throw new Error('Conflicting types')
      entries.set(token, kind)
    }
  }
  return { entries, duplicates: rows - entries.size }
}
