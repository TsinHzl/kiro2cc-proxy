// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { api } from '@/api/credentials'
import { saveBlob } from '@/lib/download'
import { storage } from '@/lib/storage'
import type {
  CreateJobRequest,
  ImageAsset,
  ImageJob,
  JobPage,
  PromptTemplate,
  TemplateUpsert,
} from '@/types/image-studio'

// ===== 模板接口 =====

export async function listImageTemplates(): Promise<PromptTemplate[]> {
  const { data } = await api.get<{ templates: PromptTemplate[] }>('/image-studio/templates')
  return data.templates ?? []
}

export async function createImageTemplate(payload: TemplateUpsert): Promise<PromptTemplate> {
  const { data } = await api.post<{ template: PromptTemplate }>('/image-studio/templates', payload)
  return data.template
}

export async function updateImageTemplate(
  id: number,
  payload: TemplateUpsert
): Promise<PromptTemplate> {
  const { data } = await api.put<{ template: PromptTemplate }>(`/image-studio/templates/${id}`, payload)
  return data.template
}

export async function deleteImageTemplate(id: number): Promise<void> {
  await api.delete(`/image-studio/templates/${id}`)
}

// ===== 任务接口 =====

export async function createImageJob(payload: CreateJobRequest): Promise<ImageJob> {
  const { data } = await api.post<{ job: ImageJob }>('/image-studio/jobs', payload)
  return data.job
}

export async function listImageJobs(params: Record<string, string>): Promise<JobPage> {
  const { data } = await api.get<JobPage>('/image-studio/jobs', { params })
  return data
}

export async function getImageJob(id: number): Promise<ImageJob> {
  const { data } = await api.get<{ job: ImageJob }>(`/image-studio/jobs/${id}`)
  return data.job
}

export async function deleteImageJob(id: number): Promise<void> {
  await api.delete(`/image-studio/jobs/${id}`)
}

// ===== 图片资产文件（带管理密码鉴权拉取 Blob） =====

export async function deleteImageAsset(assetId: string): Promise<void> {
  await api.delete(`/image-studio/assets/${encodeURIComponent(assetId)}`)
}

function assetFileUrl(assetId: string): string {
  return `/api/admin/image-studio/assets/${encodeURIComponent(assetId)}/file`
}

export async function fetchAssetBlob(assetId: string, signal?: AbortSignal): Promise<Blob> {
  const res = await fetch(assetFileUrl(assetId), {
    headers: { 'x-api-key': storage.getApiKey() ?? '' },
    signal,
  })
  if (!res.ok) {
    let msg = `HTTP ${res.status}`
    try {
      const body = (await res.json()) as { error?: { message?: string } }
      if (body.error?.message) msg = body.error.message
    } catch {
      // 非 JSON 响应保留 HTTP 状态
    }
    throw new Error(msg)
  }
  return res.blob()
}

export async function downloadImageAsset(asset: ImageAsset): Promise<void> {
  const blob = await fetchAssetBlob(asset.id)
  const fallback = `image-studio-${asset.jobId}.${asset.mimeType.split('/')[1] || 'png'}`
  saveBlob(blob, fallback)
}

export function blobToDataUrl(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => {
      if (typeof reader.result === 'string') resolve(reader.result)
      else reject(new Error('读取图片失败'))
    }
    reader.onerror = () => reject(reader.error ?? new Error('读取图片失败'))
    reader.readAsDataURL(blob)
  })
}

// ===== 剪贴板复制（兼容 HTTP 非安全上下文） =====

export async function copyTextToClipboard(text: string): Promise<boolean> {
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text)
      return true
    } catch {
      // 降级到 execCommand
    }
  }
  if (typeof document === 'undefined') return false
  try {
    const el = document.createElement('textarea')
    el.value = text
    el.setAttribute('readonly', '')
    el.style.position = 'fixed'
    el.style.top = '-9999px'
    el.style.opacity = '0'
    document.body.appendChild(el)
    el.select()
    const ok = document.execCommand('copy')
    el.remove()
    return ok
  } catch {
    return false
  }
}

async function toPngBlob(blob: Blob): Promise<Blob> {
  if (blob.type === 'image/png') return blob
  const url = URL.createObjectURL(blob)
  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image()
      el.onload = () => resolve(el)
      el.onerror = () => reject(new Error('图片解码失败'))
      el.src = url
    })
    const canvas = document.createElement('canvas')
    canvas.width = img.naturalWidth || 1
    canvas.height = img.naturalHeight || 1
    const ctx = canvas.getContext('2d')
    if (!ctx) throw new Error('Canvas 2D 上下文不可用')
    ctx.drawImage(img, 0, 0)
    const png = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'))
    if (!png) throw new Error('图片转 PNG 失败')
    return png
  } finally {
    URL.revokeObjectURL(url)
  }
}

/** 仅在安全上下文且 ClipboardItem 可用时写剪贴板；非 HTTPS（如 http://<ip>:8880）返回 'unsupported' 由调用方提示。 */
export async function copyImageToClipboard(blob: Blob): Promise<'ok' | 'unsupported' | 'error'> {
  if (
    typeof window === 'undefined' ||
    !window.isSecureContext ||
    !navigator.clipboard?.write ||
    typeof ClipboardItem === 'undefined'
  ) {
    return 'unsupported'
  }
  try {
    const png = await toPngBlob(blob)
    await navigator.clipboard.write([new ClipboardItem({ 'image/png': png })])
    return 'ok'
  } catch {
    return 'error'
  }
}

// ===== 图片 Blob URL 共享缓存（引用计数 + 空闲 LRU 上限，避免同图重复拉取与泄漏） =====

interface BlobCacheEntry {
  url: string
  refs: number
  lastUsed: number
  size: number
  /** 总解码字节近似记账：限制空闲缓存最多驻留 96MB 像素字节等效，兼顾条数上限 */
}

const MAX_CACHED_URLS = 24
const blobUrlCache = new Map<string, BlobCacheEntry>()
const inflightBlobFetches = new Map<string, Promise<string>>()
const activeUrlsByToken = new Map<string, string>()

function evictIdleBlobUrls(): void {
  if (blobUrlCache.size <= MAX_CACHED_URLS) return
  const idle = [...blobUrlCache.entries()]
    .filter(([, v]) => v.refs === 0)
    .sort((a, b) => a[1].lastUsed - b[1].lastUsed)
  for (const [key, entry] of idle) {
    if (blobUrlCache.size <= MAX_CACHED_URLS) break
    URL.revokeObjectURL(entry.url)
    blobUrlCache.delete(key)
  }
}

/** 获取共享 objectURL，返回的 token 用于 `releaseAssetObjectUrl(token)` 释放引用（重复 acquire 同一 token 先释放旧引用）。 */
export function acquireAssetObjectUrl(assetId: string, token: string): Promise<string> {
  const prevAssetId = activeUrlsByToken.get(token)
  if (prevAssetId && prevAssetId !== assetId) {
    releaseAssetObjectUrl(token)
  }
  activeUrlsByToken.set(token, assetId)

  const hit = blobUrlCache.get(assetId)
  if (hit) {
    hit.refs += 1
    hit.lastUsed = Date.now()
    return Promise.resolve(hit.url)
  }

  let promise = inflightBlobFetches.get(assetId)
  if (!promise) {
    promise = fetchAssetBlob(assetId)
      .then((blob) => {
        const url = URL.createObjectURL(blob)
        blobUrlCache.set(assetId, { url, refs: 0, lastUsed: Date.now(), size: blob.size })
        return url
      })
      .finally(() => {
        inflightBlobFetches.delete(assetId)
      })
    inflightBlobFetches.set(assetId, promise)
  }

  return promise.then((url) => {
    // 请求完成前已被释放或切换到其它图的 token 不再计入引用
    if (activeUrlsByToken.get(token) !== assetId) return url
    const entry = blobUrlCache.get(assetId)
    if (entry) {
      entry.refs += 1
      entry.lastUsed = Date.now()
    }
    evictIdleBlobUrls()
    return url
  })
}

export function releaseAssetObjectUrl(token: string): void {
  const assetId = activeUrlsByToken.get(token)
  if (!assetId) return
  activeUrlsByToken.delete(token)
  const entry = blobUrlCache.get(assetId)
  if (entry) {
    entry.refs = Math.max(0, entry.refs - 1)
    entry.lastUsed = Date.now()
  }
  evictIdleBlobUrls()
}
