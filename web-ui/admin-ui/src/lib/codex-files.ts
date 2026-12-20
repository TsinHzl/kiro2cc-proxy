// Copyright (c) 2026 Harllan He. Licensed under MIT.
import type { CodexImportKind, CodexImportResult } from '@/types/codex'

const MAX_BYTES = 2 * 1024 * 1024
const MAX_FILES = 50
const MAX_ROWS = 1000
const MAX_TOKEN_LENGTH = 32768
const ACCESS_BATCH_SIZE = 20

export function exceedsImportLimit(rows: number, bytes: number) {
  return rows > MAX_ROWS || bytes > MAX_BYTES
}

export function validSelection(files: File[]) {
  return files.length > 0 && files.length <= MAX_FILES &&
    files.reduce((size, file) => size + file.size, 0) <= MAX_BYTES
}

type Source = { file: string; position: number }
type Entry = Source & { token: string; kind: CodexImportKind }
type Reason = 'invalidAccess' | 'refreshFailed' | 'accountMissing' | 'unknownResult' | 'notSent'
type Issue = Source & { reason: Reason }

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
  if (!validSelection(files)) throw new Error('Invalid upload size')
  const entries = new Map<string, Entry>()
  let rows = 0
  for (const file of files) {
    const text = await file.text()
    if (!text.trim() || !/\.(json|txt)$/i.test(file.name)) throw new Error('Invalid file')
    const json = /\.json$/i.test(file.name)
    const parsed: unknown = json ? JSON.parse(text.trim()) : text.split(/\r?\n/)
    const values = Array.isArray(parsed) ? parsed : [parsed]
    if (!values.length) throw new Error('Empty file')
    for (const [index, value] of values.entries()) {
      if (!json && !value.trim()) continue
      if (++rows > MAX_ROWS) throw new Error('Too many accounts')
      const [kind, token] = json ? jsonToken(value) : [txtKind, value.trim()] as const
      if (token.length > MAX_TOKEN_LENGTH || !/^[\x21-\x7e]+$/.test(token)) {
        throw new Error('Invalid token')
      }
      const prior = entries.get(token)
      if (prior && prior.kind !== kind) throw new Error('Conflicting types')
      if (!prior) entries.set(token, { token, kind, file: file.name, position: index + 1 })
    }
  }
  return { entries: [...entries.values()], duplicates: rows - entries.size }
}

function failureReason(kind: CodexImportKind, error: string | null): Reason {
  if (kind === 'access_token') return 'invalidAccess'
  if (error?.startsWith('令牌里没有 ChatGPT 账号信息')) return 'accountMissing'
  return 'refreshFailed'
}

export async function importInOrder(
  entries: Entry[],
  send: (kind: CodexImportKind, tokens: string[]) => Promise<CodexImportResult[]>,
) {
  const issues: Issue[] = []
  let success = 0
  let fail = 0
  let unknown = 0
  let i = 0
  while (i < entries.length) {
    const start = i
    const kind = entries[i].kind
    const limit = kind === 'access_token' ? ACCESS_BATCH_SIZE : 1
    while (i < entries.length && entries[i].kind === kind && i - start < limit) i++
    const batch = entries.slice(start, i)
    let results: CodexImportResult[]
    try {
      results = await send(kind, batch.map(entry => entry.token))
      if (!Array.isArray(results) || results.length !== batch.length ||
          results.some(r => typeof r?.ok !== 'boolean')) throw new Error('Invalid import response')
    } catch {
      unknown = batch.length
      for (const { file, position } of batch) issues.push({ file, position, reason: 'unknownResult' })
      for (const { file, position } of entries.slice(i)) issues.push({ file, position, reason: 'notSent' })
      break
    }
    results.forEach((result, index) => {
      if (result.ok) success++
      else {
        fail++
        const { file, position } = batch[index]
        issues.push({ file, position, reason: failureReason(kind, result.error) })
      }
    })
  }
  return { success, fail, unknown, notSent: entries.length - i, issues }
}
