// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useId, useMemo, useRef, useState } from 'react'
import { ImageOff, RefreshCw } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { acquireAssetObjectUrl, releaseAssetObjectUrl } from '@/api/image-studio'
import { cn } from '@/lib/utils'

/** 通过共享 Blob URL 缓存加载鉴权图片（同图多个缩略图/画布共用一次请求，引用计数回收） */
export function useAssetImageUrl(assetId: string | undefined): { url: string | null; loading: boolean; error: boolean } {
  const [url] = useAssetImageUrls(assetId ? [assetId] : [])
  return { url: url ?? null, loading: Boolean(assetId) && url === undefined, error: url === null }
}

/** undefined 为加载中，null 为加载失败。保留原始图片顺序。 */
export function useAssetImageUrls(assetIds: string[], retry = 0) {
  const prefix = useId()
  const idsKey = assetIds.join(',')
  const stableIds = useMemo(() => (idsKey ? idsKey.split(',') : []), [idsKey])
  const [state, setState] = useState<{
    ids: string[]
    retry: number
    urls: Record<string, string | null>
  }>({ ids: [], retry: 0, urls: {} })

  useEffect(() => {
    let cancelled = false
    setState({ ids: stableIds, retry, urls: {} })
    const tokens = stableIds.map((_, i) => `${prefix}:${i}`)
    for (let i = 0; i < stableIds.length; i++) {
      const id = stableIds[i]
      if (!id) continue
      const settle = (url: string | null) => {
        if (!cancelled) setState(prev => ({ ...prev, urls: { ...prev.urls, [id]: url } }))
      }
      void acquireAssetObjectUrl(id, tokens[i]).then(settle, () => settle(null))
    }
    return () => {
      cancelled = true
      tokens.forEach((tk) => releaseAssetObjectUrl(tk))
    }
  }, [prefix, stableIds, retry])

  return stableIds.map(id => state.ids === stableIds && state.retry === retry ? state.urls[id] : undefined)
}

interface AssetImageProps {
  assetId: string
  alt: string
  className?: string
  onClick?: () => void
}

export function AssetImage({ assetId, alt, className, onClick }: AssetImageProps) {
  const { t } = useTranslation()
  const placeholder = useRef<HTMLDivElement>(null)
  const [visibleId, setVisibleId] = useState<string>()
  const visible = visibleId === assetId || typeof IntersectionObserver === 'undefined'
  useEffect(() => {
    if (visible || !placeholder.current) return
    const observer = new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) setVisibleId(assetId)
    })
    observer.observe(placeholder.current)
    return () => observer.disconnect()
  }, [assetId, visible])
  const { url, loading, error } = useAssetImageUrl(visible ? assetId : undefined)

  if (!visible) return <div ref={placeholder} className={className} aria-hidden="true" />
  if (loading) {
    return (
      <div className={cn('flex items-center justify-center bg-surface-3 text-ink-3', className)}>
        <RefreshCw className="size-4 animate-spin" aria-hidden="true" />
      </div>
    )
  }
  if (error || !url) {
    return (
      <div className={cn('flex items-center justify-center gap-1 bg-surface-3 text-[10.5px] text-ink-3', className)} title={t('imageGen.canvas.imageLoadError')}>
        <ImageOff className="size-3.5" aria-hidden="true" />
      </div>
    )
  }
  return (
    <img
      src={url}
      alt={alt}
      loading="lazy"
      onClick={onClick}
      className={cn('object-contain', className)}
      draggable={false}
    />
  )
}
