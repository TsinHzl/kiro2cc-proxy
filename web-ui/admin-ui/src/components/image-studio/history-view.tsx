// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useState } from 'react'
import { Copy, Download, Eye, ImagePlus, Pencil, RefreshCcw, Trash2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { confirmDialog } from '@/components/ui/confirm-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { Select } from '@/components/ui/select'
import { Pager } from '@/components/table-kit'
import { SearchBox, Segmented } from '@/components/toolbar'
import { cn } from '@/lib/utils'
import type { ImageAsset, ImageJob, ImageJobStatus } from '@/types/image-studio'
import { IMAGE_BASE_MODELS, formatDuration } from './image-studio-models'
import { AssetImage } from './asset-image'

export const HISTORY_PAGE_SIZE = 20

interface HistoryViewProps {
  rerunDisabled: boolean
  jobs: ImageJob[]
  total: number
  page: number
  loading: boolean
  status: string
  query: string
  model: string
  onQueryChange: (patch: { status?: string; query?: string; model?: string; page?: number }) => void
  onViewOnCanvas: (job: ImageJob) => void
  onDownload: (asset: ImageAsset) => void
  onContinueEdit: (asset: ImageAsset) => void
  onCopyPrompt: (text: string) => void
  onFillForm: (job: ImageJob) => void
  onRerun: (job: ImageJob) => void
  onDeleteJob: (job: ImageJob) => void
}

function badgeVariantForStatus(status: ImageJobStatus): 'success' | 'warning' | 'destructive' | 'secondary' {
  if (status === 'succeeded') return 'success'
  if (status === 'failed') return 'destructive'
  if (status === 'running') return 'warning'
  return 'secondary'
}

export function HistoryView({
  rerunDisabled,
  jobs,
  total,
  page,
  loading,
  status,
  query,
  model,
  onQueryChange,
  onViewOnCanvas,
  onDownload,
  onContinueEdit,
  onCopyPrompt,
  onFillForm,
  onRerun,
  onDeleteJob,
}: HistoryViewProps) {
  const { t } = useTranslation()
  const totalPages = Math.max(1, Math.ceil(total / HISTORY_PAGE_SIZE))

  const [localQuery, setLocalQuery] = useState(query)
  useEffect(() => setLocalQuery(query), [query])
  useEffect(() => {
    const timer = window.setTimeout(() => {
      if (localQuery !== query) onQueryChange({ query: localQuery, page: 1 })
    }, 300)
    return () => window.clearTimeout(timer)
  }, [localQuery])

  const hasFilters = status !== 'all' || query.trim() !== '' || model !== 'all'

  return (
    <Card className="overflow-hidden">
      <div className="flex flex-wrap items-center gap-2 border-b-[0.5px] border-hairline px-4 py-3">
        <Segmented<string>
          value={status}
          onChange={(next) => onQueryChange({ status: next, page: 1 })}
          groupLabel={t('imageGen.history.statusAll')}
          options={[
            { key: 'all', label: t('imageGen.history.statusAll') },
            { key: 'queued', label: t('imageGen.history.statusQueued') },
            { key: 'running', label: t('imageGen.history.statusRunning') },
            { key: 'succeeded', label: t('imageGen.history.statusSucceeded') },
            { key: 'failed', label: t('imageGen.history.statusFailed') },
          ]}
        />
        <SearchBox
          value={localQuery}
          onChange={setLocalQuery}
          placeholder={t('imageGen.history.searchPlaceholder')}
          clearLabel={t('imageGen.history.clearFilters')}
          shortcut={false}
          widthClass="w-full sm:w-[240px]"
        />
        <div className="w-[200px]">
          <Select value={model} onChange={(e) => onQueryChange({ model: e.target.value, page: 1 })} aria-label={t('imageGen.history.modelAll')}>
            <option value="all">{t('imageGen.history.modelAll')}</option>
            {IMAGE_BASE_MODELS.map((m) => (
              <option key={m} value={m}>{m}</option>
            ))}
          </Select>
        </div>
        {hasFilters && (
          <Button type="button" variant="ghost" size="sm" onClick={() => { setLocalQuery(''); onQueryChange({ status: 'all', query: '', model: 'all', page: 1 }) }}>
            {t('imageGen.history.clearFilters')}
          </Button>
        )}
      </div>

      {jobs.length === 0 ? (
        <div className="px-6 py-16 text-center text-[12.5px] text-ink-3">
          {loading ? <span>{t('common.loading')}</span> : t('imageGen.history.empty')}
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-3 p-4 md:grid-cols-2 xl:grid-cols-4">
          {jobs.map((job) => {
            const asset = job.assets[0]
            return (
              <div key={job.id} className="flex flex-col overflow-hidden rounded-[10px] bg-surface-2">
                <button
                  type="button"
                  onClick={() => onViewOnCanvas(job)}
                  className="relative flex h-44 w-full items-center justify-center overflow-hidden bg-surface-3 focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand"
                >
                  {asset ? (
                    <AssetImage assetId={asset.id} alt={job.prompt} className="size-full object-contain" />
                  ) : job.status === 'queued' || job.status === 'running' ? (
                    <div className="flex flex-col items-center gap-2 text-[11.5px] text-ink-2">
                      <span className="inline-block size-5 animate-spin rounded-full border-2 border-hairline-2 border-t-brand" />
                      {t(`imageGen.canvas.status.${job.status}`)}
                    </div>
                  ) : (
                    <span className="px-4 text-center text-[11px] text-ink-3">
                      {job.errorMessage ? job.errorMessage.slice(0, 120) : t('imageGen.canvas.noAssets')}
                    </span>
                  )}
                  <span className="absolute left-2 top-2">
                    <Badge variant={badgeVariantForStatus(job.status)}>{t(`imageGen.canvas.status.${job.status}`)}</Badge>
                  </span>
                </button>

                <div className="flex flex-1 flex-col p-3">
                  <div className="flex items-center justify-between font-mono text-[10.5px] text-ink-3 tabular-nums">
                    <span>#{job.id} · {job.mode === 'edit' ? t('imageGen.composer.imageToImage') : t('imageGen.composer.textToImage')}</span>
                    <span>{job.status === 'succeeded' || job.status === 'failed' ? formatDuration(job.durationMs) : '-'}</span>
                  </div>
                  <p className="mt-1.5 line-clamp-2 text-[12px] font-medium text-ink" title={job.prompt}>
                    {job.prompt}
                  </p>
                  <div className="mt-1 truncate text-[10.5px] text-ink-3" title={job.params.model}>
                    {job.params.model} · {job.params.size} · {job.params.outputFormat.toUpperCase()}
                    {job.inputImageCount > 0 ? ` · ${t('imageGen.history.refsCount', { count: job.inputImageCount })}` : ''}
                  </div>
                  {job.warning && (
                    <p className="mt-1 line-clamp-2 text-[10.5px] text-warn">{job.warning}</p>
                  )}

                  <div className="mt-auto flex flex-wrap items-center gap-1 pt-2.5">
                    <Button type="button" variant="outline" size="sm" onClick={() => onViewOnCanvas(job)}>
                      <Eye className="size-3" aria-hidden="true" />
                      {t('imageGen.history.viewCanvas')}
                    </Button>
                    {asset && (
                      <>
                        <Button type="button" variant="ghost" size="icon" className="size-7" aria-label={t('imageGen.canvas.download')} title={t('imageGen.canvas.download')} onClick={() => onDownload(asset)}>
                          <Download className="size-3.5" aria-hidden="true" />
                        </Button>
                        <Button type="button" variant="ghost" size="icon" className="size-7" aria-label={t('imageGen.canvas.continueEdit')} title={t('imageGen.canvas.continueEdit')} onClick={() => onContinueEdit(asset)}>
                          <ImagePlus className="size-3.5" aria-hidden="true" />
                        </Button>
                      </>
                    )}
                    <Button type="button" variant="ghost" size="icon" className="size-7" aria-label={t('imageGen.canvas.copyPrompt')} title={t('imageGen.canvas.copyPrompt')} onClick={() => onCopyPrompt(job.prompt)}>
                      <Copy className="size-3.5" aria-hidden="true" />
                    </Button>
                    <Button type="button" variant="ghost" size="icon" className="size-7" aria-label={t('imageGen.canvas.fillForm')} title={t('imageGen.canvas.fillForm')} onClick={() => onFillForm(job)}>
                      <Pencil className="size-3.5" aria-hidden="true" />
                    </Button>
                    <Button type="button" variant="ghost" size="icon" className="size-7" aria-label={t('imageGen.canvas.rerun')} title={t('imageGen.canvas.rerun')} disabled={rerunDisabled} onClick={() => onRerun(job)}>
                      <RefreshCcw className="size-3.5" aria-hidden="true" />
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      className={cn('size-7 text-danger hover:text-danger')}
                      aria-label={t('imageGen.history.deleteJob')}
                      title={t('imageGen.history.deleteJob')}
                      onClick={() => {
                        void (async () => {
                          const ok = await confirmDialog(t('imageGen.history.deleteJobConfirm', { id: job.id }))
                          if (ok) onDeleteJob(job)
                        })()
                      }}
                    >
                      <Trash2 className="size-3.5" aria-hidden="true" />
                    </Button>
                  </div>
                </div>
              </div>
            )
          })}
        </div>
      )}

      <div className="flex flex-wrap items-center justify-between gap-2 border-t-[0.5px] border-hairline bg-panel-foot px-4 py-2.5 text-[11.5px] text-ink-3">
        <span className="tabular-nums">{t('imageGen.history.totalCount', { total })}</span>
        <Pager page={page} totalPages={totalPages} onPage={(nextPage) => onQueryChange({ page: nextPage })} />
      </div>
    </Card>
  )
}
