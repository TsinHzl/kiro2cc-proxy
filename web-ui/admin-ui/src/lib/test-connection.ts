// Copyright (c) 2026 Harllan He. Licensed under MIT.

/** 测试连接 SSE 事件（事件名在 `event`，数据为后端 TestConnectionEvent） */
export interface TestConnectionEvent {
  event: 'start' | 'delta' | 'usage' | 'done' | 'error'
  text?: string
  model?: string
  durationMs?: number
  firstTokenMs?: number
  credits?: number
  ok?: boolean
}

/**
 * 把一段 SSE 块解析成事件。
 *
 * 事件名取自 `event:` 行，多行 `data:` 按 SSE 规范用换行拼接后再做 JSON 解析；
 * keep-alive 注释（`:` 开头）与非 JSON 数据返回 null，由调用方忽略。
 */
export function parseTestConnectionBlock(block: string): TestConnectionEvent | null {
  let name = 'message'
  const data: string[] = []
  for (const line of block.split('\n')) {
    if (line.startsWith('event:')) name = line.slice(6).trim()
    else if (line.startsWith('data:')) data.push(line.slice(5).trimStart())
  }
  if (data.length === 0) return null
  try {
    return { ...(JSON.parse(data.join('\n')) as object), event: name } as TestConnectionEvent
  } catch {
    return null
  }
}
