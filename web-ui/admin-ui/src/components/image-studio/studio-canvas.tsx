// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useState } from 'react'
import {
  ClipboardCopy,
  Copy,
  Download,
  Expand,
  ImagePlus,
  Maximize2,
  Minimize2,
  Moon,
  Pencil,
  RefreshCcw,
  RefreshCw,
  Save,
  Sparkles,
  Sun,
  Timer,
  Trash2,
  TriangleAlert,
  Grid2x2,
  Wand2,
} from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { cn } from '@/lib/utils'
import { ImageLightbox } from '@/components/playground/image-lightbox'
import type { ImageAsset, ImageJob, ImageJobStatus } from '@/types/image-studio'
import { formatBytes, formatDuration } from './image-studio-models'
import { IMAGE_STYLE_PRESETS } from './image-studio-models'
import { INSPIRATION_STARTER_IDS } from './image-studio-templates'
import { useAssetImageUrl, useAssetImageUrls } from './asset-image'

type BackdropMode = 'checker' | 'dark' | 'light'
type FitMode = 'contain' | 'actual'

interface StudioCanvasProps {
  currentJob: ImageJob | null
  onInspirationSelect: (starterIndex: number) => void
  onDownload: (asset: ImageAsset) => void
  onContinueEdit: (asset: ImageAsset) => void
  onCopyPrompt: (text: string) => void
  onCopyImage: (asset: ImageAsset) => void
  onFillForm: (job: ImageJob) => void
  onRerun: (job: ImageJob) => void
  onSaveTemplate: (job: ImageJob) => void
  onDeleteAsset: (asset: ImageAsset) => void
}

function statusBadgeVariant(status: ImageJobStatus): 'success' | 'warning' | 'destructive' | 'secondary' {
  if (status === 'succeeded') return 'success'
  if (status === 'failed') return 'destructive'
  if (status === 'running') return 'warning'
  return 'secondary'
}

function checkerboardClass(backdrop: BackdropMode): string {
  if (backdrop === 'dark') return 'bg-[#16181c]'
  if (backdrop === 'light') return 'bg-white'
  return [
    'bg-[#f4f5f7]',
    '[background-image:linear-gradient(45deg,#e6e8eb_25%,transparent_25%),linear-gradient(-45deg,#e6e8eb_25%,transparent_25%),linear-gradient(45deg,transparent_75%,#e6e8eb_75%),linear-gradient(-45deg,transparent_75%,#e6e8eb_75%)]',
    '[background-size:20px_20px]',
    '[background-position:0_0,0_10px,10px_-10px,-10px_0px]',
  ].join(' ')
}

export function StudioCanvas({
  currentJob,
  onInspirationSelect,
  onDownload,
  onContinueEdit,
  onCopyPrompt,
  onCopyImage,
  onFillForm,
  onRerun,
  onSaveTemplate,
  onDeleteAsset,
}: StudioCanvasProps) {
  const { t } = useTranslation()
  const [backdrop, setBackdrop] = useState<BackdropMode>('checker')
  const [fitMode, setFitMode] = useState<FitMode>('contain')
  const [activeAssetIdx, setActiveAssetIdx] = useState(0)
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null)
  const [elapsedSec, setElapsedSec] = useState(0)
  const [copiedPromptFlash, setCopiedPromptFlash] = useState(false)

  const jobId = currentJob?.id
  const isBusy = currentJob?.status === 'queued' || currentJob?.status === 'running'
  const assets = currentJob?.assets ?? []
  const assetIdsKey = assets.map((a) => a.id).join(',')
  const stableAssetIds = assetIdsKey ? assetIdsKey.split(',') : []

  useEffect(() => {
    setActiveAssetIdx(0)
    setFitMode('contain')
  }, [jobId])

  useEffect(() => {
    if (activeAssetIdx >= assets.length) setActiveAssetIdx(0)
  }, [activeAssetIdx, assets.length])

  useEffect(() => {
    if (!isBusy || !currentJob) {
      setElapsedSec(0)
      return
    }
    const baseTs = currentJob.startedAt ?? currentJob.createdAt
    const tick = () => setElapsedSec(Math.max(0, Math.floor((Date.now() - baseTs) / 1000)))
    tick()
    const timer = window.setInterval(tick, 1000)
    return () => window.clearInterval(timer)
  }, [isBusy, currentJob?.id, currentJob?.startedAt, currentJob?.createdAt])

  const activeAsset = assets[activeAssetIdx] ?? null
  const hasResult = Boolean(activeAsset && !isBusy)
  const urls = useAssetImageUrls(hasResult ? stableAssetIds : [])
  const singleActive = useAssetImageUrl(!hasResult && activeAsset ? activeAsset.id : undefined)
  const activeSrc = urls[activeAssetIdx] ?? singleActive.url ?? null

  const lightboxImages = urls
    .map((src, i) => (src ? { src, alt: assets[i]?.revisedPrompt || currentJob?.prompt || `image-${i + 1}` } : null))
    .filter((x): x is { src: string; alt: string } => x !== null)

  const requestedAspect = (() => {
    const s = currentJob?.params.size
    if (!s || s === 'auto') return '16 / 9'
    const [w, h] = s.split('x').map(Number)
    return w > 0 && h > 0 ? `${w} / ${h}` : '16 / 9'
  })()

  const handleCopyPrompt = (text: string) => {
    onCopyPrompt(text)
    setCopiedPromptFlash(true)
    window.setTimeout(() => setCopiedPromptFlash(false), 1600)
  }

  return (
    <Card className="flex min-w-0 flex-col overflow-hidden">
      {/* 顶部标题栏 */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-b-[0.5px] border-hairline px-4 py-3">
        <div className="flex min-w-0 items-center gap-2">
          <ImagePlus className="size-3.5 shrink-0 text-brand" aria-hidden="true" />
          <span className="text-[12.5px] font-semibold text-ink">{t('imageGen.canvas.title')}</span>
          {currentJob ? (
            <>
              <span className="font-mono text-[11px] text-ink-3">#{currentJob.id}</span>
              <Badge variant={statusBadgeVariant(currentJob.status)}>
                {t(`imageGen.canvas.status.${currentJob.status}`)}
              </Badge>
            </>
          ) : (
            <Badge variant="secondary">{t('imageGen.canvas.emptyBadge')}</Badge>
          )}
        </div>
        {hasResult && (
          <div className="flex items-center gap-1.5">
            <div className="flex items-center gap-0.5 rounded-[8px] bg-surface-3 p-0.5">
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className={cn('size-7 rounded-[6px]', backdrop === 'checker' && 'bg-surface text-ink shadow-hair')}
                aria-label={t('imageGen.canvas.backdropChecker')}
                title={t('imageGen.canvas.backdropChecker')}
                onClick={() => setBackdrop('checker')}
              >
                <Grid2x2 className="size-3.5" aria-hidden="true" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className={cn('size-7 rounded-[6px]', backdrop === 'dark' && 'bg-surface text-ink shadow-hair')}
                aria-label={t('imageGen.canvas.backdropDark')}
                title={t('imageGen.canvas.backdropDark')}
                onClick={() => setBackdrop('dark')}
              >
                <Moon className="size-3.5" aria-hidden="true" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className={cn('size-7 rounded-[6px]', backdrop === 'light' && 'bg-surface text-ink shadow-hair')}
                aria-label={t('imageGen.canvas.backdropLight')}
                title={t('imageGen.canvas.backdropLight')}
                onClick={() => setBackdrop('light')}
              >
                <Sun className="size-3.5" aria-hidden="true" />
              </Button>
            </div>
            <Button
              type="button"
              variant="outline"
              size="icon"
              className="size-[31px]"
              aria-label={fitMode === 'contain' ? t('imageGen.canvas.fitActual') : t('imageGen.canvas.fitContain')}
              title={fitMode === 'contain' ? t('imageGen.canvas.fitActual') : t('imageGen.canvas.fitContain')}
              onClick={() => setFitMode((m) => (m === 'contain' ? 'actual' : 'contain'))}
            >
              {fitMode === 'contain' ? <Maximize2 className="size-3.5" aria-hidden="true" /> : <Minimize2 className="size-3.5" aria-hidden="true" />}
            </Button>
          </div>
        )}
      </div>

      {/* 画布主体 */}
      <div className={cn('relative flex min-h-[460px] flex-1 flex-col items-center justify-center overflow-auto p-4 transition-colors', checkerboardClass(backdrop))}>
        {!currentJob && (
          <div className="flex max-w-lg flex-col items-center text-center">
            <div className="mb-5 flex items-end justify-center gap-3">
              {INSPIRATION_STARTER_IDS.map((sid, idx) => {
                const preset = IMAGE_STYLE_PRESETS.find((p) => p.id === sid)
                return (
                  <button
                    key={sid}
                    type="button"
                    onClick={() => onInspirationSelect(idx)}
                    title={t(`imageGen.starters.${sid}.title`)}
                    className={cn(
                      'group flex h-28 w-20 flex-col items-center justify-end overflow-hidden rounded-[12px] bg-gradient-to-br p-2 shadow-panel transition-transform hover:-translate-y-1 focus-visible:outline focus-visible:ring-2 focus-visible:ring-brand sm:h-36 sm:w-28',
                      preset?.swatchClass ?? 'from-slate-700 to-slate-500',
                      idx === 0 && '-rotate-6',
                      idx === 2 && 'rotate-6',
                      idx === 1 && 'h-32 sm:h-40'
                    )}
                  >
                    <span className="rounded-[4px] bg-white/90 px-1.5 py-0.5 text-[10px] font-semibold text-neutral-800 shadow-sm">
                      {t(`imageGen.starters.${sid}.title`)}
                    </span>
                  </button>
                )
              })}
            </div>
            <h2 className="text-[17px] font-semibold tracking-[-.02em] text-ink drop-shadow-none">{t('imageGen.canvas.emptyTitle')}</h2>
            <p className="mt-1.5 text-[12px] text-ink-2">{t('imageGen.canvas.emptyNote')}</p>
            <div className="mt-4 flex flex-wrap justify-center gap-2">
              {INSPIRATION_STARTER_IDS.map((sid, idx) => (
                <Button key={sid} type="button" variant="outline" size="sm" onClick={() => onInspirationSelect(idx)}>
                  <Wand2 className="size-3.5" aria-hidden="true" />
                  {t(`imageGen.starters.${sid}.title`)}
                </Button>
              ))}
            </div>
          </div>
        )}

        {currentJob && isBusy && (
          <div className="flex flex-col items-center text-center">
            <div
              className="relative flex max-h-[380px] w-full max-w-[420px] items-center justify-center overflow-hidden rounded-[12px] bg-surface-2 shadow-panel"
              style={{ aspectRatio: requestedAspect }}
            >
              <div className="absolute inset-0 animate-pulse bg-gradient-to-br from-brand-soft via-surface-2 to-brand-soft" aria-hidden="true" />
              <div className="relative z-10 flex flex-col items-center gap-3 px-4">
                <RefreshCw className="size-7 animate-spin text-brand" aria-hidden="true" />
                <div className="text-[13px] font-semibold text-ink">
                  {currentJob.status === 'queued' ? t('imageGen.canvas.queuedText') : t('imageGen.canvas.runningText')}
                </div>
                <div className="flex items-center gap-2 font-mono text-[11.5px] text-ink-2 tabular-nums">
                  <span className="rounded bg-surface px-2 py-0.5">{currentJob.params.model}</span>
                  {currentJob.params.size !== 'auto' && (
                    <span className="rounded bg-surface px-2 py-0.5">{currentJob.params.size}</span>
                  )}
                </div>
              </div>
            </div>
            <div className="mt-3 flex items-center gap-1.5 text-[12px] text-ink-2 tabular-nums">
              <Timer className="size-3.5" aria-hidden="true" />
              {t('imageGen.canvas.elapsed', { seconds: elapsedSec })}
            </div>
            <p className="mt-2 line-clamp-2 max-w-md px-3 text-[12px] text-ink-3">{currentJob.prompt}</p>
          </div>
        )}

        {currentJob && !isBusy && currentJob.status === 'failed' && assets.length === 0 && (
          <div className="flex max-w-md flex-col items-center rounded-[12px] bg-surface px-6 py-7 text-center shadow-panel">
            <TriangleAlert className="mb-3 size-8 text-danger" aria-hidden="true" />
            <div className="text-[14px] font-semibold text-ink">{t('imageGen.canvas.failedTitle')}</div>
            <p className="mt-2 break-words text-[12px] leading-relaxed text-ink-2">{currentJob.errorMessage || '-'}</p>
            <div className="mt-5 flex flex-wrap justify-center gap-2">
              <Button type="button" variant="outline" size="sm" onClick={() => onFillForm(currentJob)}>
                <Pencil className="size-3.5" aria-hidden="true" />
                {t('imageGen.canvas.fillForm')}
              </Button>
              <Button type="button" size="sm" onClick={() => onRerun(currentJob)}>
                <RefreshCcw className="size-3.5" aria-hidden="true" />
                {t('imageGen.canvas.rerun')}
              </Button>
            </div>
          </div>
        )}

        {currentJob && !isBusy && currentJob.status === 'succeeded' && !activeAsset && (
          <div className="rounded-[12px] bg-surface px-6 py-10 text-center text-[12.5px] text-ink-2 shadow-panel">
            {t('imageGen.canvas.noAssets')}
          </div>
        )}

        {hasResult && activeAsset && currentJob && (
          <div className="relative flex w-full flex-col items-center pb-14">
            {currentJob.warning && (
              <div className="mb-3 flex max-w-2xl items-start gap-2 rounded-[8px] bg-warn-soft px-3 py-2 text-[11.5px] text-warn">
                <TriangleAlert className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
                <span>{currentJob.warning}</span>
              </div>
            )}
            <div className="flex max-w-full flex-1 items-center justify-center">
              {activeSrc ? (
                <img
                  src={activeSrc}
                  alt={currentJob.prompt}
                  onClick={() => setLightboxIndex(activeAssetIdx)}
                  style={
                    fitMode === 'contain'
                      ? { maxHeight: 'min(52vh, 560px)', maxWidth: '100%' }
                      : { width: activeAsset.width > 0 ? `${activeAsset.width}px` : undefined, maxWidth: 'none' }
                  }
                  className="cursor-zoom-in rounded-[4px] object-contain shadow-panel"
                />
              ) : (
                <div className="flex items-center gap-2 rounded-[10px] bg-surface px-6 py-10 text-[12px] text-ink-2 shadow-panel">
                  <RefreshCw className="size-4 animate-spin" aria-hidden="true" />
                  {t('imageGen.canvas.loadingImage')}
                </div>
              )}
            </div>

            {assets.length > 1 && (
              <div className="mt-3 flex flex-wrap justify-center gap-2">
                {assets.map((asset, idx) => (
                  <button
                    key={asset.id}
                    type="button"
                    onClick={() => setActiveAssetIdx(idx)}
                    aria-label={`${idx + 1}`}
                    className={cn(
                      'size-14 overflow-hidden rounded-[8px] transition-all focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand',
                      idx === activeAssetIdx ? 'ring-2 ring-brand' : 'opacity-70 hover:opacity-100'
                    )}
                  >
                    <ThumbImage assetId={asset.id} alt={currentJob.prompt} />
                  </button>
                ))}
              </div>
            )}

            {/* 悬浮 dock 工具栏 */}
            <div className="absolute bottom-0 left-1/2 z-10 flex max-w-[calc(100%-1rem)] -translate-x-1/2 flex-wrap items-center justify-center gap-1 rounded-[12px] bg-glass-pop px-2 py-1.5 shadow-pop backdrop-blur">
              <Button type="button" variant="ghost" size="sm" onClick={() => setLightboxIndex(activeAssetIdx)}>
                <Expand className="size-3.5" aria-hidden="true" />
                <span className="hidden sm:inline">{t('imageGen.canvas.zoomPreview')}</span>
              </Button>
              <Button type="button" size="sm" onClick={() => onDownload(activeAsset)}>
                <Download className="size-3.5" aria-hidden="true" />
                <span className="hidden sm:inline">{t('imageGen.canvas.download')}</span>
              </Button>
              <Button type="button" variant="outline" size="sm" onClick={() => onContinueEdit(activeAsset)}>
                <ImagePlus className="size-3.5" aria-hidden="true" />
                <span className="hidden md:inline">{t('imageGen.canvas.continueEdit')}</span>
              </Button>
              <span className="mx-0.5 h-4 w-[0.5px] bg-hairline-2" aria-hidden="true" />
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className="size-[30px]"
                aria-label={t('imageGen.canvas.copyImage')}
                title={t('imageGen.canvas.copyImage')}
                onClick={() => onCopyImage(activeAsset)}
              >
                <ClipboardCopy className="size-3.5" aria-hidden="true" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className="size-[30px]"
                aria-label={t('imageGen.canvas.copyPrompt')}
                title={t('imageGen.canvas.copyPrompt')}
                onClick={() => handleCopyPrompt(currentJob.prompt)}
              >
                <Copy className="size-3.5" aria-hidden="true" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className="size-[30px]"
                aria-label={t('imageGen.canvas.fillForm')}
                title={t('imageGen.canvas.fillForm')}
                onClick={() => onFillForm(currentJob)}
              >
                <Pencil className="size-3.5" aria-hidden="true" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className="size-[30px]"
                aria-label={t('imageGen.canvas.rerun')}
                title={t('imageGen.canvas.rerun')}
                onClick={() => onRerun(currentJob)}
              >
                <RefreshCcw className="size-3.5" aria-hidden="true" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className="size-[30px]"
                aria-label={t('imageGen.canvas.saveAsTemplate')}
                title={t('imageGen.canvas.saveAsTemplate')}
                onClick={() => onSaveTemplate(currentJob)}
              >
                <Save className="size-3.5" aria-hidden="true" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className="size-[30px] text-danger hover:text-danger"
                aria-label={t('imageGen.canvas.deleteImage')}
                title={t('imageGen.canvas.deleteImage')}
                onClick={() => onDeleteAsset(activeAsset)}
              >
                <Trash2 className="size-3.5" aria-hidden="true" />
              </Button>
            </div>
          </div>
        )}
      </div>

      {/* 底部 caption + 信息栏 */}
      {hasResult && currentJob && (
        <button
          type="button"
          onClick={() => handleCopyPrompt(currentJob.prompt)}
          title={t('imageGen.canvas.copyPromptHint')}
          className="line-clamp-1 border-t-[0.5px] border-hairline bg-surface px-4 py-2 text-center text-[11.5px] text-ink-2 transition-colors hover:text-brand focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand"
        >
          {copiedPromptFlash ? t('imageGen.canvas.promptCopied') : currentJob.prompt}
        </button>
      )}
      <div className="flex flex-wrap items-center justify-between gap-2 border-t-[0.5px] border-hairline bg-surface px-4 py-2.5 font-mono text-[10.5px] text-ink-3 tabular-nums">
        {hasResult && activeAsset && currentJob ? (
          <>
            <span>
              {(activeAsset.actualSize && activeAsset.actualSize !== 'auto' ? activeAsset.actualSize : activeAsset.requestedSize).toUpperCase()}
              <span className="mx-2">·</span>
              {activeAsset.outputFormat || activeAsset.mimeType.replace('image/', '').toUpperCase()}
              <span className="mx-2">·</span>
              {formatBytes(activeAsset.bytes)}
            </span>
            <span className="flex items-center gap-2">
              <span className="hidden sm:inline">{currentJob.params.model}</span>
              <span className="inline-flex items-center gap-1">
                <Timer className="size-3" aria-hidden="true" />
                {formatDuration(currentJob.durationMs)}
              </span>
            </span>
          </>
        ) : (
          <>
            <span className="inline-flex items-center gap-1.5 font-sans text-[11px]">
              <Sparkles className="size-3 text-brand" aria-hidden="true" />
              {t('imageGen.canvas.footerMotto')}
            </span>
            <span>IMAGE STUDIO</span>
          </>
        )}
      </div>

      <ImageLightbox
        images={lightboxImages}
        index={lightboxIndex !== null && lightboxIndex < lightboxImages.length ? lightboxIndex : null}
        onIndexChange={(i) => setLightboxIndex(i)}
        onClose={() => setLightboxIndex(null)}
      />
    </Card>
  )
}

function ThumbImage({ assetId, alt }: { assetId: string; alt: string }) {
  const { url } = useAssetImageUrl(assetId)
  if (!url) return <div className="size-full bg-surface-3" />
  return <img src={url} alt={alt} className="size-full object-cover" />
}
