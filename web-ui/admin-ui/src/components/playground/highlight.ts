// Copyright (c) 2026 Harllan He. Licensed under MIT.
import hljs from 'highlight.js/lib/core'
import bash from 'highlight.js/lib/languages/bash'
import c from 'highlight.js/lib/languages/c'
import cpp from 'highlight.js/lib/languages/cpp'
import csharp from 'highlight.js/lib/languages/csharp'
import css from 'highlight.js/lib/languages/css'
import dart from 'highlight.js/lib/languages/dart'
import diff from 'highlight.js/lib/languages/diff'
import go from 'highlight.js/lib/languages/go'
import ini from 'highlight.js/lib/languages/ini'
import java from 'highlight.js/lib/languages/java'
import javascript from 'highlight.js/lib/languages/javascript'
import json from 'highlight.js/lib/languages/json'
import kotlin from 'highlight.js/lib/languages/kotlin'
import markdown from 'highlight.js/lib/languages/markdown'
import php from 'highlight.js/lib/languages/php'
import plaintext from 'highlight.js/lib/languages/plaintext'
import python from 'highlight.js/lib/languages/python'
import ruby from 'highlight.js/lib/languages/ruby'
import rust from 'highlight.js/lib/languages/rust'
import shell from 'highlight.js/lib/languages/shell'
import sql from 'highlight.js/lib/languages/sql'
import swift from 'highlight.js/lib/languages/swift'
import typescript from 'highlight.js/lib/languages/typescript'
import xml from 'highlight.js/lib/languages/xml'
import yaml from 'highlight.js/lib/languages/yaml'

/** 围栏里常见的语言别名 → highlight.js 注册名；未列出的别名落到未知并按纯文本回退 */
const ALIASES: Record<string, string> = {
  ts: 'typescript',
  tsx: 'typescript',
  js: 'javascript',
  jsx: 'javascript',
  mjs: 'javascript',
  cjs: 'javascript',
  sh: 'shell',
  zsh: 'shell',
  console: 'shell',
  html: 'xml',
  htm: 'xml',
  svg: 'xml',
  vue: 'xml',
  yml: 'yaml',
  py: 'python',
  rs: 'rust',
  kt: 'kotlin',
  kts: 'kotlin',
  cs: 'csharp',
  'c++': 'cpp',
  h: 'c',
  toml: 'ini',
  conf: 'ini',
  properties: 'ini',
  md: 'markdown',
  tex: 'plaintext',
  text: 'plaintext',
  txt: 'plaintext',
}

const LANGUAGES = {
  bash,
  c,
  cpp,
  csharp,
  css,
  dart,
  diff,
  go,
  ini,
  java,
  javascript,
  json,
  kotlin,
  markdown,
  php,
  plaintext,
  python,
  ruby,
  rust,
  shell,
  sql,
  swift,
  typescript,
  xml,
  yaml,
}

// 自动探测只在注册子集内比对，避免把未标注语言的代码误判成别的语法。
// 与上方 LANGUAGES 手工同步：新增语言时除注册外，还需确认是否加入此清单；
// 排除项为易误判的 markdown / plaintext / diff / ini，以及命中率偏低的 php / ruby。
const AUTO_LANGUAGES = [
  'typescript',
  'javascript',
  'json',
  'python',
  'rust',
  'go',
  'java',
  'dart',
  'swift',
  'kotlin',
  'c',
  'cpp',
  'csharp',
  'bash',
  'shell',
  'sql',
  'yaml',
  'xml',
  'css',
]

/** 未标注语言的代码块超过该长度时不做自动探测 */
const AUTO_DETECT_MAX_CHARS = 20_000

for (const [name, def] of Object.entries(LANGUAGES)) hljs.registerLanguage(name, def)

const ESCAPE: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;' }

/** 纯文本回退路径用：模型输出属不可信内容，未经高亮时必须转义后再交给 innerHTML */
export function escapeHtml(text: string): string {
  return text.replace(/[&<>]/g, (ch) => ESCAPE[ch])
}

function resolve(lang: string): string | null {
  const normalized = lang.toLowerCase()
  const name = ALIASES[normalized] ?? normalized
  return Object.prototype.hasOwnProperty.call(LANGUAGES, name) ? name : null
}

/** 返回高亮后的 HTML；语言未知或内容为空时返回 null，由调用方回退为纯文本渲染 */
export function highlightCode(lang: string, body: string): string | null {
  if (!body.trim()) return null
  try {
    if (lang) {
      const name = resolve(lang)
      return name ? hljs.highlight(body, { language: name, ignoreIllegals: true }).value : null
    }
    // 自动探测耗时 = 语言数 × 正文长度且在主线程同步执行，超长正文直接回退纯文本
    if (body.length > AUTO_DETECT_MAX_CHARS) return null
    const hit = hljs.highlightAuto(body, AUTO_LANGUAGES)
    return hit.relevance > 2 ? hit.value : null
  } catch {
    return null
  }
}
