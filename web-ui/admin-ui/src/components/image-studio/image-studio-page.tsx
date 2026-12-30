// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { History, LayoutTemplate, Wand2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { PageHead } from '@/components/page-head'
import { Segmented } from '@/components/toolbar'
import { confirmDialog } from '@/components/ui/confirm-dialog'
import { toast } from '@/lib/toast'
import { extractErrorMessage } from '@/lib/utils'
import { API_KEY_STORAGE_KEY } from '@/lib/storage'
import {
  clearImageAssets,
  copyImageToClipboard,
  copyTextToClipboard,
  createImageJob,
  createImageTemplate,
  deleteImageAsset,
  deleteImageJob,
  deleteImageTemplate,
  downloadImageAsset,
  fetchAssetBlob,
  blobToDataUrl,
  getImageJob,
  listImageJobs,
  listImageTemplates,
  updateImageTemplate,
} from '@/api/image-studio'
import type {
  CreateJobRequest,
  ImageAsset,
  ImageJob,
  JobParams,
  PromptTemplate,
  TemplateUpsert,
} from '@/types/image-studio'
import {
  DEFAULT_IMAGE_MODEL,
  IMAGE_STYLE_PRESETS,
  MAX_REF_BYTES,
  MAX_REF_IMAGES,
  appendReferences,
  imageRequestError,
  type BackgroundMode,
  type OutputFormat,
  buildJobsQuery,
  planRerunFromJob,
} from './image-studio-models'
import { INSPIRATION_STARTER_IDS, inspirationStyleId } from './image-studio-templates'
import { StudioComposer, type ComposerDraft } from './studio-composer'
import { StudioCanvas } from './studio-canvas'
import { StudioFilmstrip } from './studio-filmstrip'
import { PromptLibraryView } from './prompt-library-view'
import { HistoryView, HISTORY_PAGE_SIZE } from './history-view'
import { SaveTemplateDialog, type SaveTemplatePayload } from './save-template-dialog'

type StudioSubTab = 'studio' | 'prompts' | 'history'

const INITIAL_DRAFT: ComposerDraft = {
  mode: 'generate',
  prompt: '',
  model: DEFAULT_IMAGE_MODEL,
  size: 'auto',
  quality: 'auto',
  outputFormat: 'png',
  background: 'auto',
  style: '',
  inputImages: [],
}

function isJobActive(job: ImageJob | null | undefined): boolean {
  return Boolean(job && (job.status === 'queued' || job.status === 'running'))
}

function paramsToDraftPatch(params: JobParams, mode: 'generate' | 'edit'): Partial<ComposerDraft> {
  return {
    prompt: params.prompt,
    model: params.model || DEFAULT_IMAGE_MODEL,
    size: params.size || 'auto',
    quality: params.quality || 'auto',
    outputFormat: (params.outputFormat || 'png') as OutputFormat,
    background: (params.background || 'auto') as BackgroundMode,
    style: params.style || '',
    mode,
  }
}

export function ImageStudioPage() {
  const { t } = useTranslation()
  const [pageTab, setPageTab] = useState<StudioSubTab>('studio')
  const [draft, setDraft] = useState<ComposerDraft>(INITIAL_DRAFT)
  const [selectedTemplateId, setSelectedTemplateId] = useState<number | null>(null)
  const [submitting, setSubmitting] = useState(false)
  const creating = useRef(false)
  const reads = useRef(new Set<symbol>())
  const [reading, setReading] = useState(false)
  const [saveDialogOpen, setSaveDialogOpen] = useState(false)
  const [saveSourcePrompt, setSaveSourcePrompt] = useState('')
  const [saveFromDraft, setSaveFromDraft] = useState(false)
  const [saveSourceParams, setSaveSourceParams] = useState<TemplateUpsert | null>(null)
  const [savingTemplate, setSavingTemplate] = useState(false)

  const [templates, setTemplates] = useState<PromptTemplate[]>([])
  const [currentJob, setCurrentJob] = useState<ImageJob | null>(null)
  const [recentJobs, setRecentJobs] = useState<ImageJob[]>([])
  const [recentRefreshing, setRecentRefreshing] = useState(false)

  const [historyJobs, setHistoryJobs] = useState<ImageJob[]>([])
  const [historyTotal, setHistoryTotal] = useState(0)
  const [historyLoading, setHistoryLoading] = useState(false)
  const [historyQuery, setHistoryQuery] = useState({ status: 'all', query: '', model: 'all', page: 1 })
  const historyQueryRef = useRef(historyQuery)
  historyQueryRef.current = historyQuery

  const currentJobRef = useRef<ImageJob | null>(null)
  currentJobRef.current = currentJob
  const pageTabRef = useRef(pageTab)
  pageTabRef.current = pageTab

  const references = useRef<string[]>([])
  const updateDraft = useCallback((patch: Partial<ComposerDraft>) => {
    if (patch.inputImages?.length === 0) {
      reads.current.clear()
      setReading(false)
    }
    if (patch.inputImages) references.current = patch.inputImages
    setDraft((prev) => ({ ...prev, ...patch }))
  }, [])

  const readReferences = useCallback(async (read: () => Promise<string[]>) => {
    const token = Symbol()
    reads.current.add(token)
    setReading(true)
    try {
      const incoming = await read()
      if (!reads.current.has(token)) return false
      const result = appendReferences(references.current, incoming)
      if (result.overflow) toast.warning(t('imageGen.composer.refOverflow', { max: MAX_REF_IMAGES }))
      if (!result.added) return false
      updateDraft({ mode: 'edit', inputImages: result.images })
      return true
    } finally {
      if (reads.current.delete(token)) setReading(reads.current.size > 0)
    }
  }, [t, updateDraft])

  const templateSeq = useRef(0)
  const loadTemplates = useCallback(async () => {
    const seq = ++templateSeq.current
    try {
      const list = await listImageTemplates()
      if (seq === templateSeq.current) setTemplates(list)
    } catch (e) {
      if (seq === templateSeq.current) toast.error(extractErrorMessage(e))
    }
  }, [])

  const recentSeq = useRef(0)
  const historySeq = useRef(0)
  const historyBusy = useRef(false)
  const detailSeq = useRef(0)

  const loadRecentJobs = useCallback(async (showSpinner = false, notify = showSpinner) => {
    const seq = ++recentSeq.current
    setRecentRefreshing(showSpinner)
    try {
      const data = await listImageJobs({ page: '1', pageSize: '12' })
      if (seq !== recentSeq.current) return undefined
      setRecentJobs(data.jobs)
      // 同步当前展示任务（若它在最近 12 条中）
      const cur = currentJobRef.current
      if (cur) {
        const hit = data.jobs.find((j) => j.id === cur.id)
        if (hit) setCurrentJob(prev => prev?.id === hit.id ? hit : prev)
      }
      return data.jobs
    } catch (error) {
      if (seq !== recentSeq.current) return undefined
      if (notify) toast.error(extractErrorMessage(error))
      return null
    } finally {
      if (seq === recentSeq.current) setRecentRefreshing(false)
    }
  }, [])

  const loadHistoryJobs = useCallback(async (background = false) => {
    if (background && historyBusy.current) return
    const seq = ++historySeq.current
    historyBusy.current = true
    if (!background) setHistoryLoading(true)
    try {
      const q = historyQueryRef.current
      const data = await listImageJobs(
        buildJobsQuery({
          page: q.page,
          pageSize: HISTORY_PAGE_SIZE,
          status: q.status,
          q: q.query,
          model: q.model,
        })
      )
      if (seq !== historySeq.current || q !== historyQueryRef.current) return
      const lastPage = Math.max(1, Math.ceil(data.total / HISTORY_PAGE_SIZE))
      if (q.page > lastPage) {
        setHistoryQuery(prev => prev === q ? { ...prev, page: lastPage } : prev)
        return
      }
      setHistoryJobs(data.jobs)
      setHistoryTotal(data.total)
    } catch (e) {
      if (!background && seq === historySeq.current) toast.error(extractErrorMessage(e))
    } finally {
      if (seq === historySeq.current) {
        historyBusy.current = false
        if (!background) setHistoryLoading(false)
      }
    }
  }, [])

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key === API_KEY_STORAGE_KEY || event.key === null) clearImageAssets()
    }
    window.addEventListener('storage', onStorage)
    void loadTemplates()
    void loadRecentJobs(false, true)
    return () => {
      window.removeEventListener('storage', onStorage)
      reads.current.clear()
      clearImageAssets()
      templateSeq.current++
      recentSeq.current++
      historySeq.current++
      detailSeq.current++
    }
  }, [loadTemplates, loadRecentJobs])

  // 仅在切换到「历史任务」子标签时拉对应分页数据
  useEffect(() => {
    if (pageTab === 'history') void loadHistoryJobs()
  }, [pageTab, historyQuery, loadHistoryJobs])

  const hasActiveJobs = useMemo(() => {
    return (
      isJobActive(currentJob) ||
      recentJobs.some((j) => isJobActive(j)) ||
      (pageTab === 'history' && historyJobs.some((j) => isJobActive(j)))
    )
  }, [currentJob, recentJobs, historyJobs, pageTab])

  const refreshDetail = useCallback(async (id: number, background = false) => {
    const seq = ++detailSeq.current
    try {
      const fresh = await getImageJob(id)
      if (seq !== detailSeq.current) return
      setCurrentJob(prev => prev?.id === id ? fresh : prev)
      setRecentJobs(prev => prev.map(job => job.id === id ? fresh : job))
    } catch (error) {
      if (seq !== detailSeq.current || currentJobRef.current?.id !== id) return
      const status = (error as { response?: { status?: number } })?.response?.status
      if (status === 404) {
        setCurrentJob(prev => prev?.id === id ? null : prev)
        setRecentJobs(prev => prev.filter(job => job.id !== id))
      } else if (!background) toast.error(extractErrorMessage(error))
    }
  }, [])

  const pollInflightRef = useRef(false)

  // 存在进行中任务时每 4 秒轮询（页面隐藏不轮询，上一轮未完成不重入）
  useEffect(() => {
    if (!hasActiveJobs) return
    const tick = async () => {
      if (document.visibilityState !== 'visible') return
      if (pollInflightRef.current) return
      pollInflightRef.current = true
      try {
        const list = await loadRecentJobs(false)
        if (list === undefined) return
        const cur = currentJobRef.current
        if (cur && isJobActive(cur) && !list?.some(j => j.id === cur.id)) {
          await refreshDetail(cur.id, true)
        }
        if (pageTabRef.current === 'history') {
          await loadHistoryJobs(true)
        }
      } finally {
        pollInflightRef.current = false
      }
    }
    const timer = window.setInterval(() => void tick(), 4000)
    return () => window.clearInterval(timer)
  }, [hasActiveJobs, loadRecentJobs, loadHistoryJobs, refreshDetail])

  // ===== 跨子组件动作编排 =====

  const runCreateJob = useCallback(
    async (request: CreateJobRequest): Promise<ImageJob | null> => {
      if (creating.current || reads.current.size) return null
      const problem = imageRequestError(request)
      if (problem) {
        toast.warning(t(`imageGen.composer.${problem}`))
        return null
      }
      creating.current = true
      setSubmitting(true)
      try {
        const job = await createImageJob(request)
        setCurrentJob(job)
        setPageTab('studio')
        setRecentJobs((prev) => [job, ...prev.filter((j) => j.id !== job.id)].slice(0, 12))
        void loadRecentJobs(false)
        if (request.templateId) void loadTemplates()
        return job
      } catch (e) {
        toast.error(extractErrorMessage(e))
        return null
      } finally {
        creating.current = false
        setSubmitting(false)
      }
    },
    [loadRecentJobs, loadTemplates, t]
  )

  const handleComposerSubmit = useCallback(() => {
    const prompt = draft.prompt.trim()
    if (!prompt) {
      toast.warning(t('imageGen.composer.promptRequired'))
      return
    }
    if (draft.mode === 'edit' && draft.inputImages.length === 0) {
      toast.warning(t('imageGen.composer.editNeedsImages'))
      return
    }
    const req: CreateJobRequest = {
      prompt,
      model: draft.model,
      size: draft.size || 'auto',
      quality: draft.quality || 'auto',
      outputFormat: draft.outputFormat,
      background: draft.background,
      style: draft.style.trim(),
    }
    if (draft.mode === 'edit' && draft.inputImages.length > 0) {
      req.inputImages = draft.inputImages
    }
    if (selectedTemplateId !== null && selectedTemplateId > 0) {
      req.templateId = selectedTemplateId
    }
    void runCreateJob(req)
  }, [draft, selectedTemplateId, runCreateJob, t])

  const applyTemplate = useCallback((tpl: PromptTemplate) => {
    setDraft((prev) => ({
      ...prev,
      ...paramsToDraftPatch(
        {
          prompt: tpl.prompt,
          model: tpl.model || DEFAULT_IMAGE_MODEL,
          size: tpl.size || 'auto',
          quality: tpl.quality || 'auto',
          outputFormat: tpl.outputFormat || 'png',
          background: tpl.background || 'auto',
          style: tpl.style || '',
        },
        prev.mode
      ),
    }))
    setSelectedTemplateId(tpl.id > 0 ? tpl.id : null)
    setPageTab('studio')
  }, [])

  const applyPayload = useCallback((payload: TemplateUpsert) => {
    const model = payload.model || DEFAULT_IMAGE_MODEL
    setDraft((prev) => ({
      ...prev,
      prompt: payload.prompt,
      model,
      size: payload.size || 'auto',
      quality: payload.quality || 'auto',
      outputFormat: (payload.outputFormat || 'png') as OutputFormat,
      background: (payload.background || 'auto') as BackgroundMode,
      style: payload.style || '',
    }))
    setSelectedTemplateId(null)
    setPageTab('studio')
  }, [])

  const applyInspirationByIndex = useCallback(
    (index: number) => {
      const sid = INSPIRATION_STARTER_IDS[index % INSPIRATION_STARTER_IDS.length]
      const styleId = inspirationStyleId(sid)
      const preset = IMAGE_STYLE_PRESETS.find((p) => p.id === styleId)
      setDraft((prev) => ({
        ...prev,
        prompt: String(t(`imageGen.starters.${sid}.prompt`)),
        style: preset?.value ?? '',
      }))
      setSelectedTemplateId(null)
    },
    [t]
  )

  const fillFormFromJob = useCallback(
    (job: ImageJob) => {
      setDraft((prev) => ({
        ...prev,
        ...paramsToDraftPatch(job.params, job.mode === 'edit' ? 'edit' : 'generate'),
      }))
      setSelectedTemplateId(job.templateId && job.templateId > 0 ? job.templateId : null)
      setPageTab('studio')
      if (job.mode === 'edit') {
        toast.warning(t('imageGen.canvas.rerunNeedRefs'))
      } else {
        toast.success(t('imageGen.canvas.fillApplied'))
      }
    },
    [t]
  )

  const rerunFromJob = useCallback(
    (job: ImageJob) => {
      if (creating.current || reads.current.size) return
      const plan = planRerunFromJob(job, draft)
      // 两种分支都先回填该任务参数到左侧草稿
      setDraft((prev) => ({
        ...prev,
        ...paramsToDraftPatch(job.params, job.mode === 'edit' ? 'edit' : 'generate'),
      }))
      setSelectedTemplateId(job.templateId && job.templateId > 0 ? job.templateId : null)
      setPageTab('studio')
      if (plan.kind === 'submit') {
        void runCreateJob(plan.request).then((created) => {
          if (created) {
            toast.success(
              plan.messageKey === 'usingCurrentRefs'
                ? t('imageGen.canvas.rerunUsingRefs')
                : t('imageGen.canvas.rerunSubmitted')
            )
          }
        })
      } else {
        toast.warning(t('imageGen.canvas.rerunNeedRefs'))
      }
    },
    [draft, runCreateJob, t]
  )

  const continueEditFromAsset = useCallback(
    async (asset: ImageAsset) => {
      try {
        const added = await readReferences(async () => {
          const blob = await fetchAssetBlob(asset.id)
          if (blob.size > MAX_REF_BYTES) {
            toast.warning(t('imageGen.composer.imageTooLarge'))
            return []
          }
          return [await blobToDataUrl(blob)]
        })
        if (!added) return
        setPageTab('studio')
        toast.success(t('imageGen.canvas.continueEditAdded'))
      } catch {
        toast.error(t('imageGen.canvas.continueEditFailed'))
      }
    },
    [readReferences, t]
  )

  const copyPromptAction = useCallback(
    async (text: string) => {
      const ok = await copyTextToClipboard(text)
      if (ok) toast.success(t('imageGen.canvas.promptCopied'))
      else toast.warning(t('imageGen.canvas.copyFailed'))
      return ok
    },
    [t]
  )

  const copyImageAction = useCallback(
    (asset: ImageAsset) => {
      void (async () => {
        try {
          const blob = await fetchAssetBlob(asset.id)
          const res = await copyImageToClipboard(blob)
          if (res === 'ok') toast.success(t('imageGen.canvas.imageCopied'))
          else if (res === 'unsupported') toast.warning(t('imageGen.canvas.imageCopyUnsupported'))
          else toast.warning(t('imageGen.canvas.copyFailed'))
        } catch {
          toast.error(t('imageGen.canvas.copyFailed'))
        }
      })()
    },
    [t]
  )

  const downloadAssetAction = useCallback(
    (asset: ImageAsset) => {
      void downloadImageAsset(asset).catch((e) => {
        toast.error(t('imageGen.canvas.downloadFailed', { message: extractErrorMessage(e) }))
      })
    },
    [t]
  )

  const deleteAssetFromCanvas = useCallback(
    async (asset: ImageAsset) => {
      const ok = await confirmDialog(t('imageGen.canvas.deleteImageConfirm'))
      if (!ok) return
      try {
        await deleteImageAsset(asset.id)
        toast.success(t('imageGen.canvas.imageDeleted'))
        if (currentJobRef.current?.id === asset.jobId) detailSeq.current++
        setCurrentJob(prev => {
          if (prev?.id !== asset.jobId) return prev
          const assets = prev.assets.filter(item => item.id !== asset.id)
          return assets.length ? { ...prev, assets } : null
        })
        void loadRecentJobs(false)
        if (pageTabRef.current === 'history') void loadHistoryJobs()
      } catch (e) {
        toast.error(extractErrorMessage(e))
      }
    },
    [loadHistoryJobs, loadRecentJobs, t]
  )

  const openJobOnCanvas = useCallback((job: ImageJob) => {
    setCurrentJob(job)
    setPageTab('studio')
    void refreshDetail(job.id)
  }, [refreshDetail])

  const deleteJobFromHistory = useCallback(
    async (job: ImageJob) => {
      try {
        await deleteImageJob(job)
        toast.success(t('imageGen.history.jobDeleted'))
        if (currentJobRef.current?.id === job.id) setCurrentJob(null)
        await loadHistoryJobs()
        void loadRecentJobs(false)
      } catch (e) {
        const msg = extractErrorMessage(e)
        if (msg.includes('处理中')) toast.warning(t('imageGen.history.jobDeleteConflict'))
        else toast.error(msg)
      }
    },
    [loadHistoryJobs, loadRecentJobs, t]
  )

  // ===== 模板 CRUD =====

  const handleCreateTemplate = useCallback(
    async (payload: TemplateUpsert, batch = false) => {
      try {
        const created = await createImageTemplate(payload)
        if (!batch) {
          await loadTemplates()
          toast.success(t('imageGen.composer.templateSaved'))
        }
        return created
      } catch (e) {
        if (!batch) toast.error(extractErrorMessage(e))
        return null
      }
    },
    [loadTemplates, t]
  )

  const handleUpdateTemplate = useCallback(
    async (id: number, payload: TemplateUpsert | Pick<PromptTemplate, 'favorite'>) => {
      try {
        const updated = await updateImageTemplate(id, payload)
        await loadTemplates()
        toast.success(t('imageGen.composer.templateUpdated'))
        return updated
      } catch (e) {
        toast.error(extractErrorMessage(e))
        return null
      }
    },
    [loadTemplates, t]
  )

  const handleDeleteTemplate = useCallback(
    async (id: number) => {
      try {
        await deleteImageTemplate(id)
        if (selectedTemplateId === id) setSelectedTemplateId(null)
        await loadTemplates()
        toast.success(t('imageGen.composer.templateDeleted'))
      } catch (e) {
        toast.error(extractErrorMessage(e))
      }
    },
    [loadTemplates, selectedTemplateId, t]
  )

  const openSaveDialogForDraft = () => {
    const prompt = draft.prompt.trim()
    if (!prompt) return
    setSaveFromDraft(true)
    setSaveSourcePrompt(prompt)
    setSaveSourceParams({
      prompt,
      model: draft.model,
      size: draft.size || 'auto',
      quality: draft.quality || 'auto',
      outputFormat: draft.outputFormat,
      background: draft.background,
      style: draft.style,
    })
    setSaveDialogOpen(true)
  }

  const openSaveDialogForJob = (job: ImageJob) => {
    setSaveFromDraft(false)
    setSaveSourcePrompt(job.prompt)
    setSaveSourceParams({
      prompt: job.params.prompt,
      model: job.params.model,
      size: job.params.size,
      quality: job.params.quality,
      outputFormat: job.params.outputFormat,
      background: job.params.background,
      style: job.params.style,
    })
    setSaveDialogOpen(true)
  }

  const handleSaveDialogSubmit = async (payload: SaveTemplatePayload) => {
    if (!saveSourceParams) return
    setSavingTemplate(true)
    try {
      const created = await createImageTemplate({
        ...saveSourceParams,
        name: payload.name,
        tags: payload.tags,
      })
      if (saveFromDraft) setSelectedTemplateId(created.id)
      await loadTemplates()
      setSaveDialogOpen(false)
      toast.success(t('imageGen.composer.templateSaved'))
    } catch (e) {
      toast.error(extractErrorMessage(e))
    } finally {
      setSavingTemplate(false)
    }
  }

  const timelineJobs = useMemo(() => {
    if (!currentJob) return recentJobs
    return [currentJob, ...recentJobs.filter((j) => j.id !== currentJob.id)].slice(0, 12)
  }, [currentJob, recentJobs])

  return (
    <div className="space-y-4">
      <PageHead
        crumb={[t('dashboard.navMain'), t('imageGen.title')]}
        title={t('imageGen.title')}
        note={t('imageGen.subtitle')}
        actions={
          <Segmented<StudioSubTab>
            value={pageTab}
            onChange={setPageTab}
            groupLabel={t('imageGen.title')}
            options={[
              { key: 'studio', label: t('imageGen.tabs.studio'), icon: <Wand2 className="size-3.5" aria-hidden="true" /> },
              { key: 'prompts', label: t('imageGen.tabs.prompts'), icon: <LayoutTemplate className="size-3.5" aria-hidden="true" /> },
              { key: 'history', label: t('imageGen.tabs.history'), icon: <History className="size-3.5" aria-hidden="true" /> },
            ]}
          />
        }
      />

      {pageTab === 'studio' && (
        <div className="space-y-4">
          <div className="grid grid-cols-1 items-stretch gap-5 lg:grid-cols-[380px_minmax(0,1fr)] xl:grid-cols-[400px_minmax(0,1fr)]">
            <StudioComposer
              draft={draft}
              onChange={updateDraft}
              onReadReferences={readReferences}
              reading={reading}
              templates={templates}
              selectedTemplateId={selectedTemplateId}
              onSelectTemplate={applyTemplate}
              onClearTemplate={() => setSelectedTemplateId(null)}
              onSaveTemplateRequest={openSaveDialogForDraft}
              onSubmit={handleComposerSubmit}
              submitting={submitting}
            />
            <div className="flex min-w-0 flex-col gap-4 lg:h-full">
              <StudioCanvas
                rerunDisabled={submitting || reading}
                currentJob={currentJob}
                onInspirationSelect={applyInspirationByIndex}
                onDownload={downloadAssetAction}
                onContinueEdit={(asset) => void continueEditFromAsset(asset)}
                onCopyPrompt={copyPromptAction}
                onCopyImage={copyImageAction}
                onFillForm={fillFormFromJob}
                onRerun={rerunFromJob}
                onSaveTemplate={openSaveDialogForJob}
                onDeleteAsset={(asset) => void deleteAssetFromCanvas(asset)}
              />
              <StudioFilmstrip
                jobs={timelineJobs}
                currentJobId={currentJob?.id ?? null}
                onSelect={(job) => setCurrentJob(job)}
                onViewAll={() => setPageTab('history')}
                onRefresh={() => void loadRecentJobs(true)}
                refreshing={recentRefreshing}
              />
            </div>
          </div>
        </div>
      )}

      {pageTab === 'prompts' && (
        <PromptLibraryView
          templates={templates}
          onApply={applyTemplate}
          onApplyPayload={applyPayload}
          onCreate={handleCreateTemplate}
          onReload={loadTemplates}
          onUpdate={handleUpdateTemplate}
          onDelete={handleDeleteTemplate}
          onCopyPrompt={copyPromptAction}
        />
      )}

      {pageTab === 'history' && (
        <HistoryView
          rerunDisabled={submitting || reading}
          jobs={historyJobs}
          total={historyTotal}
          page={historyQuery.page}
          loading={historyLoading}
          status={historyQuery.status}
          query={historyQuery.query}
          model={historyQuery.model}
          onQueryChange={(patch) =>
            setHistoryQuery((prev) => ({
              status: patch.status ?? prev.status,
              query: patch.query !== undefined ? patch.query : prev.query,
              model: patch.model ?? prev.model,
              page: patch.page ?? prev.page,
            }))
          }
          onViewOnCanvas={openJobOnCanvas}
          onDownload={downloadAssetAction}
          onContinueEdit={(asset) => void continueEditFromAsset(asset)}
          onCopyPrompt={copyPromptAction}
          onFillForm={(job) => {
            fillFormFromJob(job)
          }}
          onRerun={rerunFromJob}
          onDeleteJob={(job) => void deleteJobFromHistory(job)}
        />
      )}

      <SaveTemplateDialog
        open={saveDialogOpen}
        initialPrompt={saveSourcePrompt}
        saving={savingTemplate}
        onClose={() => setSaveDialogOpen(false)}
        onSave={(p) => void handleSaveDialogSubmit(p)}
      />
    </div>
  )
}
