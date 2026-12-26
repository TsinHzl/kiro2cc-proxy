// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 提示词模板筛选/排序、快速选择模板排序与精选起步模板常量（纯函数，供 node --test 直接加载）。

import type { PromptTemplate, TemplateUpsert } from '../../types/image-studio.ts'

export type TemplateSortKey = 'updated' | 'used' | 'name'

export interface TemplateFilterInput {
  query?: string
  tag?: string
  favoriteOnly?: boolean
  sort?: TemplateSortKey
}

function normalizeSearch(value: string): string {
  return value.normalize('NFKC').trim().toLowerCase()
}

export function selectTemplates(
  templates: readonly PromptTemplate[],
  filter: TemplateFilterInput
): PromptTemplate[] {
  const q = normalizeSearch(filter.query ?? '')
  const tag = filter.tag && filter.tag !== 'all' ? filter.tag.toLowerCase() : ''
  const favoriteOnly = filter.favoriteOnly === true
  const sort = filter.sort ?? 'updated'

  const filtered = templates.filter((t) => {
    if (favoriteOnly && !t.favorite) return false
    if (tag && !t.tags.some((item) => item.toLowerCase() === tag)) return false
    if (!q) return true
    const haystack = [t.name, t.prompt, t.model, t.style, ...t.tags].join(' ').normalize('NFKC').toLowerCase()
    return haystack.includes(q)
  })

  return [...filtered].sort((a, b) => {
    if (sort === 'name') {
      const cmp = a.name.localeCompare(b.name, 'zh-CN')
      return cmp !== 0 ? cmp : b.id - a.id
    }
    if (sort === 'used') {
      if (b.usageCount !== a.usageCount) return b.usageCount - a.usageCount
      if (b.updatedAt !== a.updatedAt) return b.updatedAt - a.updatedAt
      return b.id - a.id
    }
    if (b.updatedAt !== a.updatedAt) return b.updatedAt - a.updatedAt
    return b.id - a.id
  })
}

/** 工作台「选择模板」浮层：收藏优先、其次使用次数降序，过滤后取前 limit 条（默认 12）。 */
export function pickQuickTemplates(
  templates: readonly PromptTemplate[],
  query = '',
  limit = 12
): PromptTemplate[] {
  const q = normalizeSearch(query)
  const filtered = templates.filter((t) => {
    if (!q) return true
    return [t.name, t.prompt, t.model, ...t.tags].join(' ').normalize('NFKC').toLowerCase().includes(q)
  })
  return [...filtered]
    .sort((a, b) => {
      if (a.favorite !== b.favorite) return a.favorite ? -1 : 1
      if (b.usageCount !== a.usageCount) return b.usageCount - a.usageCount
      return b.updatedAt - a.updatedAt
    })
    .slice(0, limit)
}

export function collectTemplateTags(templates: readonly PromptTemplate[]): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const t of templates) {
    for (const tag of t.tags) {
      const key = tag.toLowerCase()
      if (!seen.has(key)) {
        seen.add(key)
        out.push(tag)
      }
    }
  }
  return out
}

/** 按中英文逗号、分号或空白拆分标签，去空白、忽略大小写去重，最多 12 个、单个 ≤ 40 字符。 */
export function parseTemplateTags(raw: string): string[] {
  const out: string[] = []
  const seen = new Set<string>()
  for (const piece of raw.split(/[,，;；\s]+/)) {
    const tag = Array.from(piece.trim()).slice(0, 40).join('')
    if (!tag) continue
    const key = tag.toLowerCase()
    if (seen.has(key)) continue
    seen.add(key)
    out.push(tag)
    if (out.length >= 12) break
  }
  return out
}

export interface StarterMeta {
  id: string
  size: string
  styleId: string
}

export const STARTER_METAS: readonly StarterMeta[] = [
  { id: 'landscape', size: '1536x864', styleId: 'cinematic' },
  { id: 'product', size: '1024x1024', styleId: 'commerce' },
  { id: 'architecture', size: '864x1536', styleId: 'wallpaper' },
  { id: 'sticker', size: '1024x1024', styleId: 'sticker' },
  { id: 'toy', size: '1024x1024', styleId: 'toy' },
  { id: 'icon', size: '1024x1024', styleId: 'icon' },
  { id: 'poster', size: '864x1536', styleId: 'poster' },
  { id: 'anime', size: '1536x864', styleId: 'anime' },
]

/** 工作台「给我灵感」只使用前三套 starter（山野来信、日常之美、光的形状）。 */
export const INSPIRATION_STARTER_IDS: readonly string[] = ['landscape', 'product', 'architecture']

export function inspirationStyleId(id: string) {
  return STARTER_METAS.find(starter => starter.id === id)?.styleId
}

export function starterToTemplateUpsert(
  starter: StarterMeta,
  promptText: string,
  styleValue: string,
  tagLabels: readonly string[]
): TemplateUpsert {
  return {
    prompt: promptText.trim(),
    model: 'gpt-image-2.6',
    size: starter.size,
    quality: 'auto',
    outputFormat: 'png',
    background: 'auto',
    style: styleValue.trim(),
    tags: [...tagLabels],
    favorite: false,
  }
}
