// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useMemo, useState } from 'react'
import {
  Copy,
  Edit3,
  Heart,
  Layers,
  LayoutGrid,
  List,
  Plus,
  Sparkles,
  Trash2,
  Wand2,
} from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { confirmDialog } from '@/components/ui/confirm-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { Select } from '@/components/ui/select'
import { SearchBox, Toggle } from '@/components/toolbar'
import { cn } from '@/lib/utils'
import { toast } from '@/lib/toast'
import type { PromptTemplate, TemplateUpsert } from '@/types/image-studio'
import { IMAGE_STYLE_PRESETS } from './image-studio-models'
import {
  STARTER_METAS,
  collectTemplateTags,
  selectTemplates,
  starterToTemplateUpsert,
  type TemplateSortKey,
} from './image-studio-templates'
import {
  TemplateEditorDialog,
  draftToTemplateUpsert,
  emptyTemplateDraft,
  templateUpsertToDraft,
  type TemplateDraftFields,
} from './template-editor-dialog'

interface PromptLibraryViewProps {
  templates: PromptTemplate[]
  onApply: (tpl: PromptTemplate) => void
  onApplyPayload: (payload: TemplateUpsert) => void
  onCreate: (payload: TemplateUpsert, batch?: boolean) => Promise<PromptTemplate | null>
  onReload: () => Promise<void>
  onUpdate: (id: number, payload: TemplateUpsert) => Promise<PromptTemplate | null>
  onDelete: (id: number) => Promise<unknown>
  onCopyPrompt: (text: string) => void
}

export function PromptLibraryView({
  templates,
  onApply,
  onApplyPayload,
  onCreate,
  onReload,
  onUpdate,
  onDelete,
  onCopyPrompt,
}: PromptLibraryViewProps) {
  const { t } = useTranslation()
  const [query, setQuery] = useState('')
  const [tag, setTag] = useState('all')
  const [favoriteOnly, setFavoriteOnly] = useState(false)
  const [sort, setSort] = useState<TemplateSortKey>('updated')
  const [viewMode, setViewMode] = useState<'grid' | 'list'>('grid')
  const [startersOpen, setStartersOpen] = useState(false)
  const [importingAll, setImportingAll] = useState(false)

  const [editorOpen, setEditorOpen] = useState(false)
  const [editorMode, setEditorMode] = useState<'create' | 'edit' | 'duplicate'>('create')
  const [editingId, setEditingId] = useState<number | null>(null)
  const [editorDraft, setEditorDraft] = useState<TemplateDraftFields>(() => emptyTemplateDraft())
  const [saving, setSaving] = useState(false)

  const tags = useMemo(() => collectTemplateTags(templates), [templates])
  const filtered = useMemo(
    () => selectTemplates(templates, { query, tag, favoriteOnly, sort }),
    [templates, query, tag, favoriteOnly, sort]
  )

  const openEditor = (mode: 'create' | 'edit' | 'duplicate', tpl?: PromptTemplate) => {
    setEditorMode(mode)
    setEditingId(mode === 'edit' && tpl ? tpl.id : null)
    if (tpl) {
      const draft = templateUpsertToDraft(tpl)
      if (mode === 'duplicate') draft.name = `${tpl.name} ${t('imageGen.library.duplicateSuffix')}`
      setEditorDraft(draft)
    } else {
      setEditorDraft(emptyTemplateDraft())
    }
    setEditorOpen(true)
  }

  const handleSaveEditor = async (payload: TemplateUpsert) => {
    setSaving(true)
    try {
      const saved = editorMode === 'edit' && editingId !== null
        ? await onUpdate(editingId, payload)
        : await onCreate(payload)
      if (saved) setEditorOpen(false)
    } finally {
      setSaving(false)
    }
  }

  const toggleFavorite = async (tpl: PromptTemplate) => {
    await onUpdate(tpl.id, {
      name: tpl.name,
      prompt: tpl.prompt,
      model: tpl.model,
      size: tpl.size,
      quality: tpl.quality,
      outputFormat: tpl.outputFormat,
      background: tpl.background,
      style: tpl.style,
      tags: tpl.tags,
      favorite: !tpl.favorite,
    })
  }

  const handleDelete = async (tpl: PromptTemplate) => {
    const ok = await confirmDialog(t('imageGen.library.deleteConfirm'))
    if (!ok) return
    await onDelete(tpl.id)
  }

  const handleDuplicate = (tpl: PromptTemplate) => {
    void onCreate(
      draftToTemplateUpsert({
        ...templateUpsertToDraft(tpl),
        name: `${tpl.name} ${t('imageGen.library.duplicateSuffix')}`,
      })
    )
  }

  const importStarter = async (starterId: string, batch = false) => {
    const meta = STARTER_METAS.find((m) => m.id === starterId)
    if (!meta) return null
    const style = IMAGE_STYLE_PRESETS.find((s) => s.id === meta.styleId)
    const payload = starterToTemplateUpsert(
      meta,
      String(t(`imageGen.starters.${meta.id}.prompt`)),
      style?.value ?? '',
      [t('imageGen.library.starterTag'), t(style?.labelKey ?? 'imageGen.library.starterTag')]
    )
    return onCreate(payload, batch)
  }

  const importAllStarters = async () => {
    if (importingAll) return
    setImportingAll(true)
    try {
      let count = 0
      for (const meta of STARTER_METAS) {
        if (await importStarter(meta.id, true)) count++
      }
      await onReload()
      const failed = STARTER_METAS.length - count
      const message = t('imageGen.library.importAllDone', { count, failed })
      if (failed) toast.warning(message)
      else toast.success(message)
    } finally {
      setImportingAll(false)
    }
  }

  return (
    <div className="space-y-4">
      <Card className="p-4">
        <div className="flex flex-wrap items-center gap-2">
          <SearchBox
            value={query}
            onChange={setQuery}
            placeholder={t('imageGen.library.searchPlaceholder')}
            clearLabel={t('imageGen.history.clearFilters')}
            shortcut={false}
            widthClass="w-full sm:w-[280px]"
          />
          <div className="w-[140px]">
            <Select value={tag} onChange={(e) => setTag(e.target.value)} aria-label={t('imageGen.library.tagFilterAll')}>
              <option value="all">{t('imageGen.library.tagFilterAll')}</option>
              {tags.map((item) => (
                <option key={item} value={item}>{item}</option>
              ))}
            </Select>
          </div>
          <Toggle checked={favoriteOnly} onChange={setFavoriteOnly} label={t('imageGen.library.favoriteOnly')} />
          <div className="ml-auto flex flex-wrap items-center gap-2">
            <div className="w-[130px]">
              <Select value={sort} onChange={(e) => setSort(e.target.value as TemplateSortKey)} aria-label={t('imageGen.library.sortLabel')}>
                <option value="updated">{t('imageGen.library.sortUpdated')}</option>
                <option value="used">{t('imageGen.library.sortUsed')}</option>
                <option value="name">{t('imageGen.library.sortName')}</option>
              </Select>
            </div>
            <div className="flex items-center gap-0.5 rounded-[8px] bg-surface-3 p-0.5">
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className={cn('size-7', viewMode === 'grid' && 'bg-surface text-ink shadow-hair')}
                aria-label={t('imageGen.library.viewGrid')}
                title={t('imageGen.library.viewGrid')}
                onClick={() => setViewMode('grid')}
              >
                <LayoutGrid className="size-3.5" aria-hidden="true" />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className={cn('size-7', viewMode === 'list' && 'bg-surface text-ink shadow-hair')}
                aria-label={t('imageGen.library.viewList')}
                title={t('imageGen.library.viewList')}
                onClick={() => setViewMode('list')}
              >
                <List className="size-3.5" aria-hidden="true" />
              </Button>
            </div>
            <Button type="button" variant="outline" onClick={() => setStartersOpen((v) => !v)}>
              <Sparkles className="size-3.5" aria-hidden="true" />
              {t('imageGen.library.startersToggle', { count: STARTER_METAS.length })}
            </Button>
            <Button type="button" onClick={() => openEditor('create')}>
              <Plus className="size-3.5" aria-hidden="true" />
              {t('imageGen.library.newTemplate')}
            </Button>
          </div>
        </div>

        {startersOpen && (
          <div className="mt-4 border-t-[0.5px] border-hairline pt-4">
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
              <span className="text-[12.5px] font-semibold text-ink">{t('imageGen.library.startersTitle')}</span>
              <Button type="button" size="sm" variant="outline" disabled={importingAll} onClick={() => void importAllStarters()}>
                {importingAll ? t('imageGen.library.importing') : t('imageGen.library.importAll')}
              </Button>
            </div>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
              {STARTER_METAS.map((meta) => {
                const style = IMAGE_STYLE_PRESETS.find((s) => s.id === meta.styleId)
                return (
                  <div key={meta.id} className="flex flex-col overflow-hidden rounded-[10px] bg-surface-2">
                    <div className={cn('flex h-20 items-end justify-between bg-gradient-to-br p-2.5 text-white', style?.swatchClass)}>
                      <span className="rounded bg-white/90 px-1.5 py-0.5 text-[11px] font-semibold text-neutral-800">
                        {t(`imageGen.starters.${meta.id}.title`)}
                      </span>
                      <span className="rounded bg-black/45 px-1.5 py-0.5 text-[10px]">{meta.size}</span>
                    </div>
                    <div className="flex flex-1 flex-col p-2.5">
                      <p className="line-clamp-3 text-[11px] leading-relaxed text-ink-2" title={String(t(`imageGen.starters.${meta.id}.prompt`))}>
                        {t(`imageGen.starters.${meta.id}.prompt`)}
                      </p>
                      <div className="mt-auto flex items-center justify-between gap-2 pt-2.5">
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          onClick={() =>
                            onApplyPayload(
                              starterToTemplateUpsert(
                                meta,
                                String(t(`imageGen.starters.${meta.id}.prompt`)),
                                style?.value ?? '',
                                []
                              )
                            )
                          }
                        >
                          <Wand2 className="size-3" aria-hidden="true" />
                          {t('imageGen.library.apply')}
                        </Button>
                        <Button type="button" variant="ghost" size="sm" onClick={() => void importStarter(meta.id)}>
                          {t('imageGen.library.importOne')}
                        </Button>
                      </div>
                    </div>
                  </div>
                )
              })}
            </div>
          </div>
        )}
      </Card>

      {filtered.length === 0 ? (
        <Card className="px-6 py-12 text-center">
          <Layers className="mx-auto mb-2 size-6 text-ink-3" aria-hidden="true" />
          <div className="text-[13px] font-medium text-ink">{t('imageGen.library.emptyTitle')}</div>
          <div className="mt-1 text-[11.5px] text-ink-3">{t('imageGen.library.emptyHint')}</div>
        </Card>
      ) : (
        <div className={cn(viewMode === 'grid' ? 'grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3' : 'space-y-2')}>
          {filtered.map((tpl) => (
            <Card key={tpl.id} className={cn('flex p-3.5', viewMode === 'grid' ? 'flex-col' : 'flex-row items-start gap-3')}>
              <div className={cn('min-w-0', viewMode === 'grid' && 'flex-1')}>
                <div className="flex items-start justify-between gap-2">
                  <div className="truncate text-[13px] font-semibold text-ink" title={tpl.name}>{tpl.name}</div>
                  <Badge variant="secondary" className="shrink-0 tabular-nums">{t('imageGen.library.usageCount', { count: tpl.usageCount })}</Badge>
                </div>
                <p className="mt-1.5 line-clamp-3 text-[12px] leading-relaxed text-ink-2" title={tpl.prompt}>
                  {tpl.prompt}
                </p>
                {tpl.tags.length > 0 && (
                  <div className="mt-2 flex flex-wrap gap-1">
                    {tpl.tags.map((tagItem) => (
                      <span key={tagItem} className="rounded-[5px] bg-surface-3 px-1.5 py-0.5 text-[10.5px] text-ink-2">{tagItem}</span>
                    ))}
                  </div>
                )}
              </div>
              <div className={cn('flex flex-wrap items-center gap-1.5', viewMode === 'grid' ? 'mt-3 border-t-[0.5px] border-hairline pt-2.5' : 'shrink-0 flex-col items-end')}>
                <Button type="button" size="sm" onClick={() => onApply(tpl)}>
                  <Wand2 className="size-3" aria-hidden="true" />
                  {t('imageGen.library.apply')}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  className={cn('size-[28px]', tpl.favorite && 'text-danger hover:text-danger')}
                  aria-label={tpl.favorite ? t('imageGen.library.unfavorite') : t('imageGen.library.favorite')}
                  title={tpl.favorite ? t('imageGen.library.unfavorite') : t('imageGen.library.favorite')}
                  onClick={() => void toggleFavorite(tpl)}
                >
                  <Heart className={cn('size-3.5', tpl.favorite && 'fill-current')} aria-hidden="true" />
                </Button>
                <Button type="button" variant="ghost" size="icon" className="size-[28px]" aria-label={t('common.edit')} title={t('common.edit')} onClick={() => openEditor('edit', tpl)}>
                  <Edit3 className="size-3.5" aria-hidden="true" />
                </Button>
                <Button type="button" variant="ghost" size="icon" className="size-[28px]" aria-label={t('imageGen.library.duplicate')} title={t('imageGen.library.duplicate')} onClick={() => handleDuplicate(tpl)}>
                  <Copy className="size-3.5" aria-hidden="true" />
                </Button>
                <Button type="button" variant="ghost" size="sm" onClick={() => onCopyPrompt(tpl.prompt)}>
                  {t('common.copy')}
                </Button>
                <Button type="button" variant="ghost" size="icon" className="size-[28px] text-danger hover:text-danger" aria-label={t('common.delete')} title={t('common.delete')} onClick={() => void handleDelete(tpl)}>
                  <Trash2 className="size-3.5" aria-hidden="true" />
                </Button>
              </div>
            </Card>
          ))}
        </div>
      )}

      <TemplateEditorDialog
        open={editorOpen}
        mode={editorMode}
        initialDraft={editorDraft}
        saving={saving}
        onClose={() => setEditorOpen(false)}
        onSave={(p) => void handleSaveEditor(p)}
      />
    </div>
  )
}
