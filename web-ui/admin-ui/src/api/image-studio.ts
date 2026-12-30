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
  payload: TemplateUpsert | Pick<PromptTemplate, 'favorite'>
): Promise<PromptTemplate> {
  const path = `/image-studio/templates/${id}`
  const { data } = await api.put<{ template: PromptTemplate }>('prompt' in payload ? path : `${path}/favorite`, payload)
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

export async function deleteImageJob(job: ImageJob): Promise<void> {
  await api.delete(`/image-studio/jobs/${job.id}`)
  for (const asset of job.assets) invalidateAsset(asset.id)
}

// ===== 图片资产文件（带管理密码鉴权拉取 Blob） =====

export async function deleteImageAsset(assetId: string): Promise<void> {
  await api.delete(`/image-studio/assets/${encodeURIComponent(assetId)}`)
  invalidateAsset(assetId)
}

function assetFileUrl(assetId: string): string {
  return `/api/admin/image-studio/assets/${encodeURIComponent(assetId)}/file`
}

const downloads = new Map<AbortController, string>()

export async function fetchAssetBlob(assetId: string, controller = new AbortController()): Promise<Blob> {
  downloads.set(controller, assetId)
  const key = storage.getApiKey()
  try {
    const res = await fetch(assetFileUrl(assetId), {
      headers: { 'x-api-key': key ?? '' },
      cache: 'no-store',
      signal: controller.signal,
    })
    if (!res.ok) {
      if (res.status === 401 && key === storage.getApiKey()) clearImageAssets()
      let msg = `HTTP ${res.status}`
      try {
        const body = (await res.json()) as { error?: { message?: string } }
        if (body.error?.message) msg = body.error.message
      } catch {
        // 非 JSON 响应保留 HTTP 状态
      }
      throw new Error(msg)
    }
    const blob = await res.blob()
    if (controller.signal.aborted || storage.getApiKey() !== key) {
      throw new DOMException('图片请求已失效', 'AbortError')
    }
    return blob
  } finally {
    downloads.delete(controller)
  }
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

// ===== 只共享仍有使用者的图片，最后一个使用者释放时取消请求或撤销 URL =====

interface BlobCacheEntry {
  assetId: string
  controller: AbortController
  url?: string
  promise: Promise<string>
  holders: Set<string>
}

const blobUrlCache = new Map<string, BlobCacheEntry>()
const activeUrlsByToken = new Map<string, BlobCacheEntry>()

function discardEntry(entry: BlobCacheEntry) {
  if (blobUrlCache.get(entry.assetId) !== entry) return
  blobUrlCache.delete(entry.assetId)
  for (const token of entry.holders) activeUrlsByToken.delete(token)
  entry.controller.abort()
  if (entry.url) URL.revokeObjectURL(entry.url)
}

function invalidateAsset(assetId: string) {
  const entry = blobUrlCache.get(assetId)
  if (entry) discardEntry(entry)
  for (const [controller, id] of downloads) {
    if (id === assetId) controller.abort()
  }
}

export function clearImageAssets() {
  for (const entry of blobUrlCache.values()) discardEntry(entry)
  for (const controller of downloads.keys()) controller.abort()
}

/** 请求开始即登记持有者。同一个 token 重复获取同图只持有一次。 */
export function acquireAssetObjectUrl(assetId: string, token: string): Promise<string> {
  const previous = activeUrlsByToken.get(token)
  if (previous && previous === blobUrlCache.get(assetId)) return previous.promise
  if (previous) releaseAssetObjectUrl(token)
  let entry = blobUrlCache.get(assetId)
  if (!entry) {
    const controller = new AbortController()
    const pending: BlobCacheEntry = {
      assetId,
      controller,
      holders: new Set(),
      promise: fetchAssetBlob(assetId, controller).then((blob) => {
        controller.signal.throwIfAborted()
        const url = URL.createObjectURL(blob)
        pending.url = url
        return url
      }).catch((error) => {
        discardEntry(pending)
        throw error
      }),
    }
    blobUrlCache.set(assetId, pending)
    entry = pending
  }
  entry.holders.add(token)
  activeUrlsByToken.set(token, entry)
  return entry.promise
}

export function releaseAssetObjectUrl(token: string): void {
  const entry = activeUrlsByToken.get(token)
  if (!entry) return
  activeUrlsByToken.delete(token)
  entry.holders.delete(token)
  if (!entry.holders.size) discardEntry(entry)
}
