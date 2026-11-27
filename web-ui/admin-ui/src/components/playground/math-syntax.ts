// Copyright (c) 2026 Harllan He. Licensed under MIT.

export type MathBlock = { tex: string; next: number }

const DOLLAR_OPEN = /^\s*\$\$(.*)$/
const BRACKET_OPEN = /^\s*\\\[(.*)$/
const FENCE_LINE = /^\s*```/

// 跳过反斜杠转义的字符，避免 `\$$` 结尾的公式被 `\$` 的美元符提前截断
function findClose(s: string, close: string): number {
  for (let k = 0; k < s.length; k++) {
    if (s.startsWith(close, k)) return k
    if (s[k] === '\\') k++
  }
  return -1
}

/** 读取从 lines[i] 开始的块级公式（$$…$$ 或 \[…\]）。未闭合、含空行或闭合后还有正文时返回 null，交给段落处理。 */
export function readMathBlock(lines: string[], i: number): MathBlock | null {
  const dollar = DOLLAR_OPEN.exec(lines[i])
  const open = dollar ?? BRACKET_OPEN.exec(lines[i])
  if (!open) return null
  const close = dollar ? '$$' : '\\]'
  const parts: string[] = []
  let rest = open[1]
  for (let j = i; j < lines.length; j++) {
    if (j > i) {
      if (FENCE_LINE.test(lines[j])) return null
      rest = lines[j]
    }
    const at = findClose(rest, close)
    if (at >= 0) {
      if (rest.slice(at + close.length).trim() !== '') return null
      parts.push(rest.slice(0, at))
      const tex = parts.join('\n').trim()
      return tex === '' ? null : { tex, next: j + 1 }
    }
    if (j > i && rest.trim() === '') return null
    parts.push(rest)
  }
  return null
}
