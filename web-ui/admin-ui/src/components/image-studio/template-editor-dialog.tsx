// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Select } from '@/components/ui/select'
import { Segmented } from '@/components/toolbar'
import { cn } from '@/lib/utils'
import type { TemplateUpsert } from '@/types/image-studio'
import {
  ASPECT_RATIO_IDS,
  DEFAULT_IMAGE_MODEL,
  IMAGE_BASE_MODELS,
  IMAGE_SIZE_TIERS,
  IMAGE_STYLE_PRESETS,
  type BackgroundMode,
  type ImageSizeTier,
  type OutputFormat,
  aspectForSize,
  composeImageModel,
  normalizeQualityForModel,
  qualityOptionsForModel,
  sizeForAspect,
  splitImageModel,
} from './image-studio-models'
import { parseTemplateTags } from './image-studio-templates'

export interface TemplateDraftFields {
  name: string
  tagsText: string
  prompt: string
  model: string
  size: string
  quality: string
  outputFormat: OutputFormat
  background: BackgroundMode
  style: string
}

export function emptyTemplateDraft(defaultModel = DEFAULT_IMAGE_MODEL): TemplateDraftFields {
  return {
    name: '',
    tagsText: '',
    prompt: '',
    model: defaultModel,
    size: 'auto',
    quality: 'auto',
    outputFormat: 'png',
    background: 'auto',
    style: '',
  }
}

export function templateUpsertToDraft(
  t: Pick<TemplateUpsert, 'name' | 'tags' | 'prompt' | 'model' | 'size' | 'quality' | 'outputFormat' | 'background' | 'style'> & { prompt: string }
): TemplateDraftFields {
  const model = t.model || DEFAULT_IMAGE_MODEL
  const rawSize = (t.size || 'auto').toLowerCase()
  return {
    name: t.name ?? '',
    tagsText: (t.tags ?? []).join(', '),
    prompt: t.prompt,
    model,
    size: rawSize === '' ? 'auto' : rawSize,
    quality: normalizeQualityForModel(model, t.quality || 'auto'),
    outputFormat: (t.outputFormat || 'png') as OutputFormat,
    background: (t.background || 'auto') as BackgroundMode,
    style: t.style || '',
  }
}

export function draftToTemplateUpsert(draft: TemplateDraftFields): TemplateUpsert {
  return {
    name: draft.name.trim(),
    prompt: draft.prompt.trim(),
    model: draft.model,
    size: draft.size || 'auto',
    quality: draft.quality || 'auto',
    outputFormat: draft.outputFormat || 'png',
    background: draft.background || 'auto',
    style: draft.style.trim(),
    tags: parseTemplateTags(draft.tagsText),
  }
}

interface TemplateEditorDialogProps {
  open: boolean
  mode: 'create' | 'edit' | 'duplicate'
  initialDraft: TemplateDraftFields
  saving: boolean
  onClose: () => void
  onSave: (payload: TemplateUpsert) => void
}

export function TemplateEditorDialog({
  open,
  mode,
  initialDraft,
  saving,
  onClose,
  onSave,
}: TemplateEditorDialogProps) {
  const { t } = useTranslation()
  const [draft, setDraft] = useState<TemplateDraftFields>(initialDraft)

  useEffect(() => {
    if (open) setDraft(initialDraft)
  }, [open, initialDraft])

  const { base, tier } = splitImageModel(draft.model)
  const aspect = aspectForSize(tier, draft.size)

  const patch = (p: Partial<TemplateDraftFields>) => setDraft((prev) => ({ ...prev, ...p }))

  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's') {
        e.preventDefault()
        if (!saving && draft.prompt.trim()) onSave(draftToTemplateUpsert(draft))
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [open, saving, draft, onSave])

  const titleKey =
    mode === 'create' ? 'imageGen.library.newTemplateTitle' : mode === 'edit' ? 'imageGen.library.editTemplateTitle' : 'imageGen.library.copyTemplateTitle'

  return (
    <Dialog open={open} onOpenChange={(v) => { if (!v) onClose() }}>
      <DialogContent className="max-h-[90vh] max-w-2xl overflow-y-auto">
        <DialogHeader>
          <DialogTitle>{t(titleKey)}</DialogTitle>
        </DialogHeader>

        <div className="grid gap-3 sm:grid-cols-2">
          <div>
            <label htmlFor="tpl-editor-name" className="mb-1 block text-[12px] font-medium text-ink-2">{t('imageGen.composer.templateNameLabel')}</label>
            <Input id="tpl-editor-name" value={draft.name} maxLength={100} onChange={(e) => patch({ name: e.target.value })} placeholder={t('imageGen.composer.templateNamePlaceholder')} />
          </div>
          <div>
            <label htmlFor="tpl-editor-tags" className="mb-1 block text-[12px] font-medium text-ink-2">{t('imageGen.composer.tagsLabel')}</label>
            <Input id="tpl-editor-tags" value={draft.tagsText} onChange={(e) => patch({ tagsText: e.target.value })} placeholder={t('imageGen.composer.tagsPlaceholder')} />
          </div>
        </div>

        <div>
          <label htmlFor="tpl-editor-prompt" className="mb-1 block text-[12px] font-medium text-ink-2">{t('imageGen.library.promptField')}</label>
          <textarea
            id="tpl-editor-prompt"
            value={draft.prompt}
            onChange={(e) => patch({ prompt: e.target.value })}
            rows={5}
            className={cn(
              'w-full resize-y rounded-[7px] border-[0.5px] border-hairline-2 bg-surface-2 px-3 py-2 text-[12.5px] leading-6 text-ink outline-none placeholder:text-ink-3 focus:border-brand',
            )}
            placeholder={t('imageGen.composer.promptPlaceholder')}
          />
        </div>

        <div className="grid gap-3 sm:grid-cols-2">
          <div>
            <label htmlFor="tpl-editor-model" className="mb-1 block text-[12px] font-medium text-ink-2">{t('imageGen.composer.modelLabel')}</label>
            <Select
              id="tpl-editor-model"
              value={base}
              onChange={(e) => {
                const model = composeImageModel(e.target.value, tier)
                patch({ model, quality: normalizeQualityForModel(model, draft.quality) })
              }}
            >
              {IMAGE_BASE_MODELS.map((m) => (
                <option key={m} value={m}>{m}</option>
              ))}
            </Select>
          </div>
          <div>
            <span className="mb-1 block text-[12px] font-medium text-ink-2">{t('imageGen.composer.tierLabel')}</span>
            <Segmented<ImageSizeTier>
              value={tier}
              onChange={(nextTier) => {
                const model = composeImageModel(base, nextTier)
                patch({ model, size: sizeForAspect(nextTier, aspect ?? 'auto') })
              }}
              groupLabel={t('imageGen.composer.tierLabel')}
              options={IMAGE_SIZE_TIERS.map((item) => ({ key: item, label: item.toUpperCase() }))}
            />
          </div>
        </div>

        <div>
          <span id="tpl-editor-aspect" className="mb-1 block text-[12px] font-medium text-ink-2">{t('imageGen.composer.aspectLabel')}</span>
          <div role="group" aria-labelledby="tpl-editor-aspect" className="flex flex-wrap gap-1.5">
            {ASPECT_RATIO_IDS.map((ratio) => {
              const on = aspect === ratio
              return (
                <button
                  key={ratio}
                  type="button"
                  aria-pressed={on}
                  onClick={() => patch({ size: sizeForAspect(tier, ratio) })}
                  className={cn(
                    'rounded-[7px] px-3 py-1.5 text-[12px] font-medium transition-colors focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand',
                    on ? 'bg-brand-soft text-brand' : 'bg-surface-2 text-ink-2 hover:bg-surface-3'
                  )}
                >
                  {ratio === 'auto' ? t('imageGen.composer.aspectAuto') : ratio}
                </button>
              )
            })}
          </div>
        </div>

        <div className="grid gap-3 sm:grid-cols-3">
          <div>
            <label htmlFor="tpl-editor-quality" className="mb-1 block text-[12px] font-medium text-ink-2">{t('imageGen.composer.qualityLabel')}</label>
            <Select id="tpl-editor-quality" value={draft.quality} onChange={(e) => patch({ quality: e.target.value })}>
              {qualityOptionsForModel(draft.model).map((q) => {
                const key = q === 'auto' ? 'qualityAuto' : `quality${q.charAt(0).toUpperCase()}${q.slice(1)}`
                return <option key={q} value={q}>{t(`imageGen.composer.${key}`)}</option>
              })}
            </Select>
          </div>
          <div>
            <label htmlFor="tpl-editor-format" className="mb-1 block text-[12px] font-medium text-ink-2">{t('imageGen.composer.formatLabel')}</label>
            <Select id="tpl-editor-format" value={draft.outputFormat} onChange={(e) => patch({ outputFormat: e.target.value as OutputFormat })}>
              <option value="png">PNG</option>
              <option value="webp">WebP</option>
              <option value="jpeg">JPEG</option>
            </Select>
          </div>
          <div>
            <label htmlFor="tpl-editor-background" className="mb-1 block text-[12px] font-medium text-ink-2">{t('imageGen.composer.backgroundLabel')}</label>
            <Select id="tpl-editor-background" value={draft.background} onChange={(e) => patch({ background: e.target.value as BackgroundMode })}>
              <option value="auto">{t('imageGen.composer.bgAuto')}</option>
              <option value="opaque">{t('imageGen.composer.bgOpaque')}</option>
              <option value="transparent">{t('imageGen.composer.bgTransparent')}</option>
            </Select>
          </div>
        </div>

        <div>
          <label htmlFor="tpl-editor-style" className="mb-1 block text-[12px] font-medium text-ink-2">{t('imageGen.composer.customStyleLabel')}</label>
          <Input id="tpl-editor-style" value={draft.style} onChange={(e) => patch({ style: e.target.value })} placeholder={t('imageGen.composer.customStylePlaceholder')} />
          <div className="mt-2 flex flex-wrap gap-1.5">
            {IMAGE_STYLE_PRESETS.map((preset) => {
              const on = draft.style === preset.value
              return (
                <button
                  key={preset.id}
                  type="button"
                  aria-pressed={on}
                  onClick={() => patch({ style: on ? '' : preset.value })}
                  className={cn(
                    'rounded-[6px] px-2 py-1 text-[11px] transition-colors focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand',
                    on ? 'bg-brand-soft font-semibold text-brand' : 'bg-surface-2 text-ink-2 hover:bg-surface-3'
                  )}
                >
                  {t(preset.labelKey)}
                </button>
              )
            })}
          </div>
        </div>

        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose} disabled={saving}>
            {t('common.cancel')}
          </Button>
          <Button type="button" disabled={saving || !draft.prompt.trim()} onClick={() => onSave(draftToTemplateUpsert(draft))}>
            {t('common.save')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
