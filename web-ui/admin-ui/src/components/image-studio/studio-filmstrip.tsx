// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useRef } from 'react'
import { ChevronLeft, ChevronRight, History, ImageOff, RefreshCw, TriangleAlert } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { cn } from '@/lib/utils'
import type { ImageJob } from '@/types/image-studio'
import { formatRelativeTime } from './image-studio-models'
import { AssetImage } from './asset-image'

interface StudioFilmstripProps {
  jobs: ImageJob[]
  currentJobId: number | null
  onSelect: (job: ImageJob) => void
  onViewAll: () => void
  onRefresh: () => void
  refreshing: boolean
}

export function StudioFilmstrip({
  jobs,
  currentJobId,
  onSelect,
  onViewAll,
  onRefresh,
  refreshing,
}: StudioFilmstripProps) {
  const { t } = useTranslation()
  const scrollerRef = useRef<HTMLDivElement>(null)

  const relLabels = {
    justNow: t('imageGen.time.justNow'),
    minutes: t('imageGen.time.minutes', { count: '{{count}}' }),
    hours: t('imageGen.time.hours', { count: '{{count}}' }),
    days: t('imageGen.time.days', { count: '{{count}}' }),
  }

  return (
    <Card className="overflow-hidden">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b-[0.5px] border-hairline px-4 py-2.5">
        <div className="flex items-center gap-2">
          <History className="size-3.5 text-brand" aria-hidden="true" />
          <span className="text-[12px] font-semibold text-ink">{t('imageGen.filmstrip.title')}</span>
          <Badge variant="secondary">{jobs.length}</Badge>
        </div>
        <div className="flex items-center gap-1.5">
          {jobs.length > 4 && (
            <>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className="size-7"
                aria-label={t('imageGen.filmstrip.scrollLeft')}
                title={t('imageGen.filmstrip.scrollLeft')}
                onClick={() => scrollerRef.current?.scrollBy({ left: -280, behavior: 'smooth' })}
              >
                <ChevronLeft className="size-3.5" aria-hidden="true" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className="size-7"
                aria-label={t('imageGen.filmstrip.scrollRight')}
                title={t('imageGen.filmstrip.scrollRight')}
                onClick={() => scrollerRef.current?.scrollBy({ left: 280, behavior: 'smooth' })}
              >
                <ChevronRight className="size-3.5" aria-hidden="true" />
              </Button>
            </>
          )}
          <Button type="button" variant="ghost" size="sm" onClick={onViewAll}>
            {t('imageGen.filmstrip.viewAll')}
            <span aria-hidden="true">↗</span>
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-7"
            aria-label={t('imageGen.filmstrip.refresh')}
            title={t('imageGen.filmstrip.refresh')}
            onClick={onRefresh}
          >
            <RefreshCw className={cn('size-3.5', refreshing && 'animate-spin')} aria-hidden="true" />
          </Button>
        </div>
      </div>

      {jobs.length === 0 ? (
        <div className="px-4 py-5 text-[11.5px] text-ink-3">{t('imageGen.filmstrip.empty')}</div>
      ) : (
        <div ref={scrollerRef} className="flex gap-2.5 overflow-x-auto px-4 py-3">
          {jobs.map((job) => {
            const firstAsset = job.assets[0]
            const active = job.id === currentJobId
            return (
              <button
                key={job.id}
                type="button"
                onClick={() => onSelect(job)}
                title={`${job.prompt} · ${formatRelativeTime(job.createdAt, Date.now(), relLabels)}`}
                className={cn(
                  'flex w-[210px] shrink-0 items-center gap-2.5 rounded-[10px] bg-surface-2 p-2 text-left transition-all hover:bg-surface-3 focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand',
                  active && 'ring-1 ring-brand bg-brand-soft'
                )}
              >
                <div className="relative size-12 shrink-0 overflow-hidden rounded-[7px] bg-surface-3">
                  {firstAsset ? (
                    <AssetImage assetId={firstAsset.id} alt={job.prompt} className="size-full object-cover" />
                  ) : job.status === 'queued' || job.status === 'running' ? (
                    <div className="flex size-full items-center justify-center">
                      <RefreshCw className="size-4 animate-spin text-brand" aria-hidden="true" />
                    </div>
                  ) : job.status === 'failed' ? (
                    <div className="flex size-full items-center justify-center">
                      <TriangleAlert className="size-4 text-danger" aria-hidden="true" />
                    </div>
                  ) : (
                    <div className="flex size-full items-center justify-center text-ink-3">
                      <ImageOff className="size-4" aria-hidden="true" />
                    </div>
                  )}
                  <span
                    aria-hidden="true"
                    className={cn(
                      'absolute bottom-1 right-1 size-2 rounded-full ring-1 ring-white',
                      job.status === 'succeeded' && 'bg-ok',
                      job.status === 'failed' && 'bg-danger',
                      job.status === 'running' && 'bg-warn',
                      job.status === 'queued' && 'bg-hairline-2'
                    )}
                  />
                </div>
                <div className="min-w-0 flex-1">
                  <div className="line-clamp-2 break-words text-[11.5px] font-medium leading-snug text-ink">
                    {job.prompt}
                  </div>
                  <div className="mt-1 text-[10.5px] text-ink-3">
                    {formatRelativeTime(job.createdAt, Date.now(), relLabels)}
                  </div>
                </div>
              </button>
            )
          })}
        </div>
      )}
    </Card>
  )
}
