// Copyright (c) 2026 Harllan He. Licensed under MIT.
import katex from 'katex'
import 'katex/dist/katex.min.css'

export function renderMath(tex: string, display: boolean): string {
  return katex.renderToString(tex, {
    displayMode: display,
    throwOnError: false,
    trust: false,
    strict: 'ignore',
    maxSize: 20,
    maxExpand: 1000,
  })
}
