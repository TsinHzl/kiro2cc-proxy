// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useId, useMemo, useState } from 'react'
import { ImageOff, RefreshCw } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { acquireAssetObjectUrl, releaseAssetObjectUrl } from '@/api/image-studio'
import { cn } from '@/lib/utils'

/** 通过共享 Blob URL 缓存加载鉴权图片（同图多个缩略图/画布共用一次请求，引用计数回收） */
export function useAssetImageUrl(assetId: string | undefined): { url: string | null; loading: boolean; error: boolean } {
  const token = useId()
  const [state, setState] = useState<{ url: string | null; loading: boolean; error: boolean }>({
    url: null,
    loading: Boolean(assetId),
    error: false,
  })

  useEffect(() => {
    if (!assetId) {
      setState({ url: null, loading: false, error: false })
      return
    }
    let cancelled = false
    setState({ url: null, loading: true, error: false })
    acquireAssetObjectUrl(assetId, token)
      .then((url) => {
        if (!cancelled) setState({ url, loading: false, error: false })
      })
      .catch(() => {
        if (!cancelled) setState({ url: null, loading: false, error: true })
      })
    return () => {
      cancelled = true
      releaseAssetObjectUrl(token)
    }
  }, [assetId, token])

  return state
}

/** 批量获取图片 URL（按入参顺序对齐，未加载完成的槽位为 undefined），供 Lightbox 多图切换使用 */
export function useAssetImageUrls(assetIds: string[]): (string | undefined)[] {
  const prefix = useId()
  const idsKey = assetIds.join(',')
  const [urls, setUrls] = useState<Record<string, string>>({})

  const stableIds = useMemo(() => (idsKey ? idsKey.split(',') : []), [idsKey])

  useEffect(() => {
    let cancelled = false
    const tokens = stableIds.map((_, i) => `${prefix}:${i}`)
    for (let i = 0; i < stableIds.length; i++) {
      const id = stableIds[i]
      if (!id) continue
      acquireAssetObjectUrl(id, tokens[i]).then((url) => {
        if (!cancelled) setUrls((prev) => (prev[id] === url ? prev : { ...prev, [id]: url }))
      }).catch(() => {})
    }
    return () => {
      cancelled = true
      tokens.forEach((tk) => releaseAssetObjectUrl(tk))
    }
  }, [idsKey, prefix, stableIds])

  return stableIds.map((id) => urls[id])
}

interface AssetImageProps {
  assetId: string
  alt: string
  className?: string
  onClick?: () => void
}

export function AssetImage({ assetId, alt, className, onClick }: AssetImageProps) {
  const { t } = useTranslation()
  const { url, loading, error } = useAssetImageUrl(assetId)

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
