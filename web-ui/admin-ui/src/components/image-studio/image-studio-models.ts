// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 生图工作台的模型、尺寸档位、画面比例、风格预设与历史查询参数等纯常量与纯函数。
// 注意：本文件不 import 任何运行时模块（仅 import type），以便 node --test 原生剥离类型后直接加载。

import type { CreateJobRequest, ImageJob } from '../../types/image-studio.ts'

export const IMAGE_BASE_MODELS = [
  'gpt-image-2',
  'gpt-image-2.5-flare',
  'gpt-image-2.5-sunburst',
  'gpt-image-2.6',
  'gpt-image-2.6-flare',
  'gpt-image-2.6-sunburst',
] as const

export const DEFAULT_IMAGE_MODEL = 'gpt-image-2.6-sunburst'
export const MAX_REF_IMAGES = 10
export const MAX_REF_BYTES = 20 * 1024 * 1024
export const MAX_STYLE_CHARS = 2000
const MAX_REQUEST_BYTES = 48 * 1024 * 1024

export const PROMPT_LIMIT = 8000

export function promptLength(prompt: string) {
  return Array.from(prompt.trim()).length
}

export function imageRequestError(request: CreateJobRequest) {
  if (promptLength(request.prompt) > PROMPT_LIMIT) return 'promptTooLong'
  if (Array.from(request.style?.trim() ?? '').length > MAX_STYLE_CHARS) return 'styleTooLong'
  if (request.inputImages?.length && new Blob([JSON.stringify(request)]).size > MAX_REQUEST_BYTES) {
    return 'requestTooLarge'
  }
  return null
}

export function appendReferences(current: string[], incoming: string[]) {
  const accepted = incoming.slice(0, Math.max(0, MAX_REF_IMAGES - current.length))
  return {
    images: [...current, ...accepted],
    added: accepted.length,
    overflow: accepted.length < incoming.length,
  }
}

export type ImageSizeTier = '1k' | '2k' | '4k'
export type AspectRatioId = 'auto' | '1:1' | '16:9' | '9:16'
export type ImageQuality = 'auto' | 'low' | 'medium' | 'high' | 'xhigh' | 'max'
export type OutputFormat = 'png' | 'webp' | 'jpeg'
export type BackgroundMode = 'auto' | 'opaque' | 'transparent'

export const IMAGE_SIZE_TIERS: readonly ImageSizeTier[] = ['1k', '2k', '4k']
export const ASPECT_RATIO_IDS: readonly AspectRatioId[] = ['auto', '1:1', '16:9', '9:16']

const SIZE_MAP: Record<ImageSizeTier, Record<Exclude<AspectRatioId, 'auto'>, string>> = {
  '1k': { '1:1': '1024x1024', '16:9': '1536x864', '9:16': '864x1536' },
  '2k': { '1:1': '2048x2048', '16:9': '2560x1440', '9:16': '1440x2560' },
  '4k': { '1:1': '2880x2880', '16:9': '3840x2160', '9:16': '2160x3840' },
}

export interface StylePresetMeta {
  id: string
  labelKey: string
  value: string
  /** Tailwind 渐变类，用于风格卡片的缩略色块（配合语义色不会引入低对比度文字） */
  swatchClass: string
}

export const IMAGE_STYLE_PRESETS: readonly StylePresetMeta[] = [
  {
    id: 'cinematic',
    labelKey: 'imageGen.styles.cinematic',
    value:
      'Cinematic realistic photography, natural light, subtle film grain, rich but controlled color grading, soft shadows, professional composition, high detail.',
    swatchClass: 'from-neutral-700 via-stone-600 to-amber-900',
  },
  {
    id: 'commerce',
    labelKey: 'imageGen.styles.commerce',
    value:
      'Clean commercial product photography, premium studio lighting, crisp edges, realistic materials, neutral background, catalog-ready composition, high detail.',
    swatchClass: 'from-slate-200 via-white to-slate-300',
  },
  {
    id: 'sticker',
    labelKey: 'imageGen.styles.sticker',
    value:
      'Cute sticker illustration, bold clean outline, simple readable shapes, vibrant colors, playful expression, isolated subject, transparent-background friendly.',
    swatchClass: 'from-rose-200 via-amber-100 to-sky-200',
  },
  {
    id: 'toy',
    labelKey: 'imageGen.styles.toy',
    value:
      'Premium 3D designer toy style, soft rounded forms, glossy vinyl material, studio render lighting, collectible figure presentation, charming details.',
    swatchClass: 'from-indigo-400 via-purple-400 to-pink-300',
  },
  {
    id: 'icon',
    labelKey: 'imageGen.styles.icon',
    value:
      'Modern flat vector icon style, geometric shapes, simple silhouette, balanced negative space, clean edges, limited color palette, app-icon ready.',
    swatchClass: 'from-sky-400 via-cyan-400 to-teal-400',
  },
  {
    id: 'poster',
    labelKey: 'imageGen.styles.poster',
    value:
      'Vintage editorial poster style, bold typography space, textured print grain, strong focal composition, retro color palette, dramatic visual hierarchy.',
    swatchClass: 'from-orange-700 via-amber-600 to-yellow-700',
  },
  {
    id: 'anime',
    labelKey: 'imageGen.styles.anime',
    value:
      'Polished anime illustration style, expressive character design, clean line art, soft cel shading, luminous color accents, detailed atmosphere.',
    swatchClass: 'from-violet-400 via-fuchsia-300 to-sky-300',
  },
  {
    id: 'wallpaper',
    labelKey: 'imageGen.styles.wallpaper',
    value:
      'Minimal premium wallpaper style, spacious composition, refined lighting, elegant color contrast, calm background depth, suitable for desktop or mobile wallpaper.',
    swatchClass: 'from-slate-800 via-slate-600 to-slate-400',
  },
]

export function stylePresetByValue(value: string): StylePresetMeta | undefined {
  return IMAGE_STYLE_PRESETS.find((p) => p.value === value)
}

export function splitImageModel(model: string): { base: string; tier: ImageSizeTier } {
  const trimmed = (model || '').trim()
  const lower = trimmed.toLowerCase()
  for (const tier of ['2k', '4k'] as const) {
    const suffix = `-${tier}`
    if (lower.endsWith(suffix) && trimmed.length > suffix.length) {
      const base = trimmed.slice(0, -suffix.length)
      if (base.toLowerCase().startsWith('gpt-image-')) return { base, tier }
    }
  }
  return { base: trimmed, tier: '1k' }
}

export function composeImageModel(base: string, tier: ImageSizeTier): string {
  if (tier === '2k') return `${base}-2k`
  if (tier === '4k') return `${base}-4k`
  return base
}

export function normalizeBaseModel(base: string): string {
  const b = base.trim()
  return (IMAGE_BASE_MODELS as readonly string[]).includes(b) ? b : DEFAULT_IMAGE_MODEL
}

export function sizeForAspect(tier: ImageSizeTier, ratio: AspectRatioId): string {
  if (ratio === 'auto') return 'auto'
  return SIZE_MAP[tier]?.[ratio] ?? SIZE_MAP['1k'][ratio]
}

/** 尺寸反查比例：不在当前档位比例表中且非 auto 时返回 null（保留自定义尺寸不篡改）。 */
export function aspectForSize(tier: ImageSizeTier, size: string): AspectRatioId | null {
  const raw = (size || '').trim().toLowerCase()
  if (raw === '' || raw === 'auto') return 'auto'
  for (const ratio of ASPECT_RATIO_IDS) {
    if (ratio !== 'auto' && SIZE_MAP[tier][ratio] === raw) return ratio
  }
  return null
}

export function supportsExtendedQuality(model: string): boolean {
  const { base } = splitImageModel(model)
  const lower = base.toLowerCase()
  return lower.startsWith('gpt-image-2.5') || lower.startsWith('gpt-image-2.6')
}

export function qualityOptionsForModel(model: string): ImageQuality[] {
  if (supportsExtendedQuality(model)) {
    return ['auto', 'low', 'medium', 'high', 'xhigh', 'max']
  }
  return ['auto', 'low', 'medium', 'high']
}

export function normalizeQualityForModel(model: string, quality: string): string {
  if ((quality === 'xhigh' || quality === 'max') && !supportsExtendedQuality(model)) {
    return 'high'
  }
  return quality || 'auto'
}

export interface JobsQueryInput {
  page: number
  pageSize: number
  status?: string
  q?: string
  model?: string
}

/** 历史任务分页查询参数序列化：只带非默认/非空筛选值。 */
export function buildJobsQuery(input: JobsQueryInput): Record<string, string> {
  const params: Record<string, string> = {
    page: String(Math.max(1, Math.floor(input.page) || 1)),
    pageSize: String(Math.min(100, Math.max(1, Math.floor(input.pageSize) || 20))),
  }
  if (input.status && input.status !== 'all') params.status = input.status
  if (input.q && input.q.trim()) params.q = input.q.trim()
  if (input.model && input.model !== 'all') params.model = input.model
  return params
}

export interface RerunPlan {
  kind: 'submit' | 'fillOnly'
  request: CreateJobRequest
  messageKey?: 'usingCurrentRefs' | 'missingReference'
}

/**
 * 重新生成计划纯函数：
 * - 文生图：直接用该任务参数提交（不带参考图）。
 * - 图生图：仅复用图生图模式下可见的参考图，否则只回填，不发请求。
 */
export function planRerunFromJob(
  job: ImageJob,
  draft: { mode: 'edit' | 'generate'; inputImages: string[] },
  defaultModel = DEFAULT_IMAGE_MODEL
): RerunPlan {
  const p = job.params
  const base: CreateJobRequest = {
    prompt: p.prompt,
    model: p.model || defaultModel,
    size: p.size || 'auto',
    quality: p.quality || 'auto',
    outputFormat: p.outputFormat || 'png',
    background: p.background || 'auto',
    style: p.style || '',
  }
  if (job.mode === 'edit') {
    if (draft.mode === 'edit' && draft.inputImages.length > 0) {
      return {
        kind: 'submit',
        request: { ...base, inputImages: [...draft.inputImages] },
        messageKey: 'usingCurrentRefs',
      }
    }
    return {
      kind: 'fillOnly',
      request: base,
      messageKey: 'missingReference',
    }
  }
  return { kind: 'submit', request: base }
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B'
  if (bytes < 1024) return `${Math.round(bytes)} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`
}

export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '0 ms'
  if (ms < 1000) return `${Math.round(ms)} ms`
  return `${(ms / 1000).toFixed(1)} s`
}

export function formatRelativeTime(
  ts: number,
  now = Date.now(),
  labels: { justNow: string; minutes: string; hours: string; days: string } = {
    justNow: 'just now',
    minutes: '{{count}}m',
    hours: '{{count}}h',
    days: '{{count}}d',
  }
): string {
  const diff = Math.max(0, now - ts)
  const sec = Math.floor(diff / 1000)
  if (sec < 60) return labels.justNow
  const min = Math.floor(sec / 60)
  if (min < 60) return labels.minutes.replace('{{count}}', String(min))
  const hr = Math.floor(min / 60)
  if (hr < 24) return labels.hours.replace('{{count}}', String(hr))
  return labels.days.replace('{{count}}', String(Math.floor(hr / 24)))
}
