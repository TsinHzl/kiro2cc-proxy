// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useMemo, useRef, useState } from 'react'
import {
  Clapperboard,
  ChevronDown,
  Eraser,
  ImagePlus,
  Images,
  LayoutTemplate,
  Maximize,
  Monitor,
  Package,
  Palette,
  Save,
  ShoppingBag,
  SlidersHorizontal,
  Sparkles,
  Square,
  Sticker,
  Upload,
  Wand2,
  X,
} from 'lucide-react'
import type { LucideIcon } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { FIELD_BOX } from '@/components/ui/input'
import { Select } from '@/components/ui/select'
import { Segmented } from '@/components/toolbar'
import { cn } from '@/lib/utils'
import { toast } from '@/lib/toast'
import type { ImageMode, PromptTemplate } from '@/types/image-studio'
import {
  ASPECT_RATIO_IDS,
  DEFAULT_IMAGE_MODEL,
  IMAGE_BASE_MODELS,
  IMAGE_SIZE_TIERS,
  IMAGE_STYLE_PRESETS,
  MAX_REF_BYTES,
  MAX_REF_IMAGES,
  PROMPT_LIMIT,
  type AspectRatioId,
  type BackgroundMode,
  type ImageSizeTier,
  type OutputFormat,
  aspectForSize,
  normalizeBaseModel,
  normalizeQualityForModel,
  promptLength,
  qualityOptionsForModel,
  sizeForAspect,
  splitImageModel,
} from './image-studio-models'
import { INSPIRATION_STARTER_IDS, inspirationStyleId } from './image-studio-templates'
import { QuickTemplatePicker } from './save-template-dialog'

const PRESET_ICONS: Record<string, LucideIcon> = {
  cinematic: Clapperboard,
  commerce: ShoppingBag,
  sticker: Sticker,
  toy: Package,
  icon: LayoutTemplate,
  poster: Palette,
  anime: Sparkles,
  wallpaper: Monitor,
}

export interface ComposerDraft {
  mode: ImageMode
  prompt: string
  model: string
  size: string
  quality: string
  outputFormat: OutputFormat
  background: BackgroundMode
  style: string
  inputImages: string[]
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => (typeof reader.result === 'string' ? resolve(reader.result) : reject(new Error('read failed')))
    reader.onerror = () => reject(reader.error ?? new Error('read failed'))
    reader.readAsDataURL(file)
  })
}

async function fileToSupportedDataUrl(file: File): Promise<string> {
  const supported = ['image/png', 'image/jpeg', 'image/webp', 'image/gif']
  if (supported.includes(file.type.toLowerCase())) {
    return readFileAsDataUrl(file)
  }
  // 其它图片格式（如 BMP）通过 canvas 转成 PNG，避免上游接口拒绝
  const rawUrl = await readFileAsDataUrl(file)
  return new Promise((resolve, reject) => {
    const img = new Image()
    img.onload = () => {
      try {
        const canvas = document.createElement('canvas')
        canvas.width = img.naturalWidth || 1
        canvas.height = img.naturalHeight || 1
        const ctx = canvas.getContext('2d')
        if (!ctx) throw new Error('canvas unavailable')
        ctx.drawImage(img, 0, 0)
        const url = canvas.toDataURL('image/png')
        if (url === 'data:,') throw new Error('encode failed')
        resolve(url)
      } catch (error) {
        reject(error)
      }
    }
    img.onerror = () => reject(new Error('decode failed'))
    img.src = rawUrl
  })
}

export function dataUrlsToPromptStripped(p: string): string {
  return p.slice(0, PROMPT_LIMIT)
}

interface StudioComposerProps {
  draft: ComposerDraft
  onChange: (patch: Partial<ComposerDraft>) => void
  onReadReferences: (read: () => Promise<string[]>) => Promise<boolean>
  reading: boolean
  templates: PromptTemplate[]
  selectedTemplateId: number | null
  onSelectTemplate: (tpl: PromptTemplate) => void
  onClearTemplate: () => void
  onSaveTemplateRequest: () => void
  onSubmit: () => void
  submitting: boolean
  onModalVisibilityChange?: (open: boolean) => void
}

export function StudioComposer({
  draft,
  onChange,
  onReadReferences,
  reading,
  templates,
  selectedTemplateId,
  onSelectTemplate,
  onClearTemplate,
  onSaveTemplateRequest,
  onSubmit,
  submitting,
}: StudioComposerProps) {
  const { t } = useTranslation()
  const fileInputRef = useRef<HTMLInputElement>(null)
  const promptRef = useRef<HTMLTextAreaElement>(null)
  const inspirationIndexRef = useRef(0)
  const [advancedOpen, setAdvancedOpen] = useState(false)
  const [dragOver, setDragOver] = useState(false)

  const { base, tier } = splitImageModel(draft.model)
  const aspect = aspectForSize(tier, draft.size)
  const ratioLabel = aspect === 'auto' ? t('imageGen.composer.ratioAutoLabel') : aspect ?? t('imageGen.composer.customSize', { size: draft.size })

  const modelOptions = useMemo(() => {
    const list = [...IMAGE_BASE_MODELS] as string[]
    if (base && !list.includes(base) && base.toLowerCase().startsWith('gpt-image-')) list.unshift(base)
    return list
  }, [base])

  const qualityOptions = qualityOptionsForModel(draft.model)
  const charCount = promptLength(draft.prompt)

  const appendImages = async (files: File[]) => {
    const images = files.filter((f) => f.type.startsWith('image/'))
    if (images.length === 0) {
      if (files.length > 0) toast.warning(t('imageGen.composer.nonImageSkipped'))
      return
    }
    const candidates = images.filter((f) => f.size <= MAX_REF_BYTES)
    if (candidates.length !== images.length) toast.warning(t('imageGen.composer.imageTooLarge'))
    const room = MAX_REF_IMAGES - draft.inputImages.length
    if (candidates.length > room) {
      toast.warning(t('imageGen.composer.refOverflow', { max: MAX_REF_IMAGES }))
    }
    const added = await onReadReferences(async () => {
      const urls: string[] = []
      for (const f of candidates.slice(0, room)) {
        try {
          const url = await fileToSupportedDataUrl(f)
          const end = url.endsWith('==') ? 2 : url.endsWith('=') ? 1 : 0
          const bytes = (url.length - url.indexOf(',') - 1) / 4 * 3 - end
          if (bytes > MAX_REF_BYTES) toast.warning(t('imageGen.composer.imageTooLarge'))
          else urls.push(url)
        } catch {
          toast.error(t('imageGen.composer.imageReadFailed'))
        }
      }
      return urls
    })
    if (added && draft.mode !== 'edit') toast.success(t('imageGen.composer.autoSwitchedEdit'))
  }

  // 页面（工作台子视图）挂载期间支持全局粘贴图片；弹窗打开时忽略
  useEffect(() => {
    const onPaste = (e: ClipboardEvent) => {
      if (document.querySelector('[role="dialog"][data-state="open"]')) return
      const items = e.clipboardData?.items
      if (!items) return
      const files: File[] = []
      for (const item of Array.from(items)) {
        if (item.kind === 'file') {
          const f = item.getAsFile()
          if (f && f.type.startsWith('image/')) files.push(f)
        }
      }
      if (files.length > 0) {
        e.preventDefault()
        void appendImages(files)
      }
    }
    window.addEventListener('paste', onPaste)
    return () => window.removeEventListener('paste', onPaste)
  })

  const applyInspiration = () => {
    const id = INSPIRATION_STARTER_IDS[inspirationIndexRef.current % INSPIRATION_STARTER_IDS.length]
    inspirationIndexRef.current += 1
    const styleId = inspirationStyleId(id)
    const style = IMAGE_STYLE_PRESETS.find((s) => s.id === styleId)
    const promptText = String(t(`imageGen.starters.${id}.prompt`))
    onChange({ prompt: promptText, style: style?.value ?? '' })
    onClearTemplate()
    promptRef.current?.focus()
  }

  const changeTier = (nextTier: ImageSizeTier) => {
    const currentRatio = aspect ?? 'auto'
    onChange({
      model: nextTier === '1k' ? normalizeBaseModel(base) : `${base}-${nextTier}`,
      size: sizeForAspect(nextTier, currentRatio),
    })
  }

  const changeBaseModel = (nextBase: string) => {
    const model = tier === '1k' ? nextBase : `${nextBase}-${tier}`
    onChange({
      model,
      quality: normalizeQualityForModel(model, draft.quality),
    })
  }

  const changeRatio = (nextRatio: AspectRatioId) => {
    onChange({ size: sizeForAspect(tier, nextRatio) })
  }

  const clearForm = () => {
    onChange({
      mode: 'generate',
      prompt: '',
      model: DEFAULT_IMAGE_MODEL,
      size: 'auto',
      quality: 'auto',
      outputFormat: 'png',
      background: 'auto',
      style: '',
      inputImages: [],
    })
    onClearTemplate()
  }

  const hasCustomDraft =
    draft.prompt !== '' ||
    draft.mode !== 'generate' ||
    draft.model !== DEFAULT_IMAGE_MODEL ||
    draft.size !== 'auto' ||
    draft.quality !== 'auto' ||
    draft.outputFormat !== 'png' ||
    draft.background !== 'auto' ||
    draft.style !== '' ||
    draft.inputImages.length > 0 ||
    selectedTemplateId !== null

  const advancedCount =
    (draft.quality !== 'auto' ? 1 : 0) +
    (draft.outputFormat !== 'png' ? 1 : 0) +
    (draft.background !== 'auto' ? 1 : 0) +
    (draft.style.trim() !== '' && !IMAGE_STYLE_PRESETS.some((s) => s.value === draft.style) ? 1 : 0)

  const selectedPreset = IMAGE_STYLE_PRESETS.find((s) => s.value === draft.style)
  const formatUpper = draft.outputFormat.toUpperCase()
  const qualityLabel = t(`imageGen.composer.quality${draft.quality === 'auto' ? 'Auto' : draft.quality.charAt(0).toUpperCase() + draft.quality.slice(1)}`)

  return (
    <Card
      className={cn(
        'flex flex-col overflow-visible transition-shadow',
        dragOver && 'ring-2 ring-brand'
      )}
      onDragOver={(e) => {
        e.preventDefault()
        setDragOver(true)
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragOver(false)
      }}
      onDrop={(e) => {
        e.preventDefault()
        setDragOver(false)
        void appendImages(Array.from(e.dataTransfer.files))
      }}
    >
      {/* 面板标题条 */}
      <div className="flex items-center justify-between border-b-[0.5px] border-hairline px-4 py-3">
        <div className="flex items-center gap-2 text-[12.5px] font-semibold text-ink">
          <SlidersHorizontal className="size-3.5 text-brand" aria-hidden="true" />
          {t('imageGen.composer.title')}
        </div>
        <span className="text-[10px] font-semibold tracking-[.12em] text-ink-3">{t('imageGen.composer.badge')}</span>
      </div>

      <div className="flex flex-col gap-4 p-4">
        {/* 文生图 / 图生图 */}
        <Segmented<ImageMode>
          appearance="transparent"
          value={draft.mode}
          onChange={(mode) => onChange({ mode })}
          groupLabel={t('imageGen.composer.title')}
          options={[
            {
              key: 'generate',
              label: t('imageGen.composer.textToImage'),
              icon: <Wand2 className="size-3.5" aria-hidden="true" />,
            },
            {
              key: 'edit',
              label: t('imageGen.composer.imageToImage'),
              icon: <Images className="size-3.5" aria-hidden="true" />,
            },
          ]}
        />

        {/* 提示词 */}
        <div>
          <div className="mb-1.5 flex items-center justify-between">
            <span className="text-[12px] font-medium text-ink">{t('imageGen.composer.promptLabel')}</span>
            <Button type="button" variant="ghost" size="sm" className="text-brand hover:text-brand" onClick={applyInspiration}>
              <Sparkles className="size-3.5" aria-hidden="true" />
              {t('imageGen.composer.inspire')}
            </Button>
          </div>
          <div className="overflow-hidden rounded-[8px] border-[0.5px] border-hairline-2 bg-surface-2 focus-within:border-brand">
            <textarea
              ref={promptRef}
              value={draft.prompt}
              onChange={(e) => onChange({ prompt: e.target.value })}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && !e.nativeEvent.isComposing) {
                  e.preventDefault()
                  if (!submitting && !reading) onSubmit()
                }
              }}
              placeholder={t('imageGen.composer.promptPlaceholder')}
              rows={5}
              className="block max-h-[280px] min-h-[118px] w-full resize-y bg-transparent px-3 pt-2.5 pb-1.5 text-[12.5px] leading-6 text-ink outline-none placeholder:text-ink-3"
            />
            <div className="flex flex-wrap items-center justify-between gap-2 border-t-[0.5px] border-hairline px-2.5 py-1.5 text-[10.5px] text-ink-3">
              <span className={cn('tabular-nums', charCount > PROMPT_LIMIT && 'font-semibold text-danger')}>
                {t('imageGen.composer.charCount', { count: charCount })}
              </span>
              <span className="flex items-center gap-2">
                <span className="hidden sm:inline">{t('imageGen.composer.pasteHint')}</span>
                <kbd className="rounded-[4px] bg-surface-3 px-1.5 py-0.5 font-mono text-[10px] text-ink-2">⌘ / Ctrl ↵</kbd>
              </span>
            </div>
          </div>

          {/* 选择模板 / 存为模板 */}
          <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2">
            <QuickTemplatePicker
              templates={templates}
              selectedTemplateId={selectedTemplateId}
              onSelect={onSelectTemplate}
              onClear={onClearTemplate}
            />
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="text-ink-2 hover:text-brand"
              disabled={!draft.prompt.trim()}
              onClick={onSaveTemplateRequest}
            >
              <Save className="size-3.5" aria-hidden="true" />
              {t('imageGen.composer.saveTemplate')}
            </Button>
          </div>
        </div>

        {/* 图生图参考图面板 */}
        {draft.mode === 'edit' && (
          <div className="rounded-[8px] bg-surface-2 p-2.5">
            <div className="mb-2 flex items-center justify-between gap-2">
              <div>
                <div className="text-[12px] font-medium text-ink">{t('imageGen.composer.refTitle')}</div>
                <div className="text-[10.5px] text-ink-3">{t('imageGen.composer.refHint', { max: MAX_REF_IMAGES })}</div>
              </div>
              <div className="flex items-center gap-1.5">
                <Button type="button" variant="outline" size="sm" onClick={() => fileInputRef.current?.click()}>
                  <Upload className="size-3.5" aria-hidden="true" />
                  {t('imageGen.composer.uploadImage')}
                </Button>
                {draft.inputImages.length > 0 && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    aria-label={t('imageGen.composer.clearImages')}
                    title={t('imageGen.composer.clearImages')}
                    onClick={() => onChange({ inputImages: [] })}
                  >
                    <Eraser className="size-3.5" aria-hidden="true" />
                  </Button>
                )}
              </div>
            </div>
            <input
              ref={fileInputRef}
              type="file"
              accept="image/*"
              multiple
              hidden
              onChange={(e) => {
                void appendImages(Array.from(e.target.files ?? []))
                e.target.value = ''
              }}
            />
            {draft.inputImages.length === 0 ? (
              <button
                type="button"
                onClick={() => fileInputRef.current?.click()}
                className="flex w-full flex-col items-center justify-center gap-1.5 rounded-[7px] border border-dashed border-hairline-2 bg-surface py-5 text-[11.5px] text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand"
              >
                <ImagePlus className="size-5" aria-hidden="true" />
                {t('imageGen.composer.uploadImage')}
              </button>
            ) : (
              <div className="grid grid-cols-4 gap-2 sm:grid-cols-5">
                {draft.inputImages.map((src, idx) => (
                  <div key={`${idx}-${src.slice(0, 24)}`} className="group relative aspect-square overflow-hidden rounded-[6px] bg-surface-3">
                    <img src={src} alt={`${idx + 1}`} className="size-full object-cover" />
                    <span className="absolute left-1 top-1 rounded-[3px] bg-black/55 px-1 text-[9px] font-semibold text-white tabular-nums">
                      {idx + 1}
                    </span>
                    <button
                      type="button"
                      aria-label={t('imageGen.composer.removeImage', { index: idx + 1 })}
                      onClick={() => onChange({ inputImages: draft.inputImages.filter((_, i) => i !== idx) })}
                      className="absolute right-1 top-1 grid size-5 place-items-center rounded-full bg-black/65 text-white transition-opacity hover:bg-danger focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand"
                    >
                      <X className="size-3" aria-hidden="true" />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}

        {/* 模型 + 1K/2K/4K */}
        <div>
          <div className="mb-1.5 flex items-center justify-between text-[12px] font-medium text-ink">
            <span>{t('imageGen.composer.modelLabel')}</span>
            <span className="text-[10.5px] font-normal text-ink-3">{tier.toUpperCase()}</span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <div className="min-w-[160px] flex-1">
              <Select value={base} onChange={(e) => changeBaseModel(e.target.value)} aria-label={t('imageGen.composer.modelLabel')}>
                {modelOptions.map((m) => (
                  <option key={m} value={m}>{m}</option>
                ))}
              </Select>
            </div>
            <Segmented<ImageSizeTier>
              size="sm"
              value={tier}
              onChange={changeTier}
              groupLabel={t('imageGen.composer.tierLabel')}
              options={IMAGE_SIZE_TIERS.map((tValue) => ({
                key: tValue,
                label: tValue.toUpperCase(),
              }))}
            />
          </div>
        </div>

        {/* 画面比例 */}
        <div>
          <div className="mb-1.5 flex items-center justify-between text-[12px] font-medium text-ink">
            <span>{t('imageGen.composer.aspectLabel')}</span>
            <span className="font-mono text-[10.5px] font-normal text-ink-3 tabular-nums" title={ratioLabel}>
              {draft.size === 'auto' ? t('imageGen.composer.ratioAutoLabel') : draft.size}
            </span>
          </div>
          <div className="grid grid-cols-4 gap-2">
            {ASPECT_RATIO_IDS.map((ratio) => {
              const active = aspect === ratio
              return (
                <button
                  key={ratio}
                  type="button"
                  onClick={() => changeRatio(ratio)}
                  aria-pressed={active}
                  className={cn(
                    'flex flex-col items-center justify-center gap-1.5 rounded-[8px] bg-surface-2 py-2.5 text-[11px] text-ink-2 transition-colors focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand',
                    active ? 'bg-brand-soft font-semibold text-brand ring-1 ring-brand' : 'hover:bg-surface-3 hover:text-ink'
                  )}
                >
                  {ratio === 'auto' ? (
                    <Maximize className="size-[18px]" aria-hidden="true" />
                  ) : ratio === '1:1' ? (
                    <Square className="size-[16px]" aria-hidden="true" />
                  ) : ratio === '16:9' ? (
                    <span className="block h-[12px] w-[20px] rounded-[2px] border-[1.5px] border-current" aria-hidden="true" />
                  ) : (
                    <span className="block h-[20px] w-[12px] rounded-[2px] border-[1.5px] border-current" aria-hidden="true" />
                  )}
                  <span>{ratio === 'auto' ? t('imageGen.composer.aspectAuto') : ratio}</span>
                </button>
              )
            })}
          </div>
        </div>

        {/* 风格预设 */}
        <div>
          <div className="mb-1.5 flex items-center justify-between">
            <span className="flex items-center gap-1 text-[12px] font-medium text-ink">
              <Sparkles className="size-3.5 text-brand" aria-hidden="true" />
              {t('imageGen.composer.styleTitle')}
            </span>
            {draft.style && (
              <Button type="button" variant="link" size="sm" className="h-auto p-0 text-[11px]" onClick={() => onChange({ style: '' })}>
                {t('imageGen.composer.clearStyle')}
              </Button>
            )}
          </div>
          <div className="grid grid-cols-4 gap-2">
            {IMAGE_STYLE_PRESETS.map((preset) => {
              const Icon = PRESET_ICONS[preset.id] ?? Sparkles
              const active = draft.style === preset.value
              return (
                <button
                  key={preset.id}
                  type="button"
                  aria-pressed={active}
                  onClick={() => onChange({ style: active ? '' : preset.value })}
                  className={cn(
                    'overflow-hidden rounded-[8px] bg-surface-2 text-left transition-all focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand',
                    active ? 'ring-2 ring-brand' : 'ring-1 ring-transparent hover:bg-surface-3'
                  )}
                >
                  <div className={cn('flex h-11 items-center justify-center bg-gradient-to-br text-white', preset.swatchClass)}>
                    <Icon className="size-4" aria-hidden="true" />
                  </div>
                  <div className="truncate px-1.5 py-1.5 text-center text-[10.5px] font-medium text-ink" title={t(preset.labelKey)}>
                    {t(preset.labelKey)}
                  </div>
                </button>
              )
            })}
          </div>
        </div>

        {/* 高级参数折叠区 */}
        <div className="rounded-[8px] bg-surface-2">
          <button
            type="button"
            aria-expanded={advancedOpen}
            onClick={() => setAdvancedOpen((v) => !v)}
            className="flex w-full items-center justify-between px-3 py-2 text-[12px] font-medium text-ink-2 transition-colors hover:text-ink focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand"
          >
            <span className="flex items-center gap-2">
              {t('imageGen.composer.advancedTitle')}
              {advancedCount > 0 && (
                <span className="rounded-full bg-brand-soft px-1.5 py-0.5 text-[10px] font-semibold text-brand tabular-nums">
                  {advancedCount}
                </span>
              )}
            </span>
            <ChevronDownIcon open={advancedOpen} />
          </button>
          {advancedOpen && (
            <div className="space-y-3 border-t-[0.5px] border-hairline px-3 py-3">
              <div>
                <label className="mb-1 block text-[11.5px] text-ink-2">{t('imageGen.composer.qualityLabel')}</label>
                <Select
                  value={draft.quality}
                  onChange={(e) => onChange({ quality: e.target.value })}
                  aria-label={t('imageGen.composer.qualityLabel')}
                >
                  {qualityOptions.map((q) => {
                    const key =
                      q === 'auto' ? 'qualityAuto' : `quality${q.charAt(0).toUpperCase()}${q.slice(1)}`
                    return (
                      <option key={q} value={q}>{t(`imageGen.composer.${key}`)}</option>
                    )
                  })}
                </Select>
              </div>
              <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                <div>
                  <label className="mb-1 block text-[11.5px] text-ink-2">{t('imageGen.composer.formatLabel')}</label>
                  <Select
                    value={draft.outputFormat}
                    onChange={(e) => onChange({ outputFormat: e.target.value as OutputFormat })}
                    aria-label={t('imageGen.composer.formatLabel')}
                  >
                    <option value="png">PNG</option>
                    <option value="webp">WebP</option>
                    <option value="jpeg">JPEG</option>
                  </Select>
                </div>
                <div>
                  <label className="mb-1 block text-[11.5px] text-ink-2">{t('imageGen.composer.backgroundLabel')}</label>
                  <Select
                    value={draft.background}
                    onChange={(e) => onChange({ background: e.target.value as BackgroundMode })}
                    aria-label={t('imageGen.composer.backgroundLabel')}
                  >
                    <option value="auto">{t('imageGen.composer.bgAuto')}</option>
                    <option value="opaque">{t('imageGen.composer.bgOpaque')}</option>
                    <option value="transparent">{t('imageGen.composer.bgTransparent')}</option>
                  </Select>
                </div>
              </div>
              <div>
                <label htmlFor="studio-custom-style" className="mb-1 block text-[11.5px] text-ink-2">{t('imageGen.composer.customStyleLabel')}</label>
                <input
                  id="studio-custom-style"
                  value={draft.style}
                  onChange={(e) => onChange({ style: e.target.value })}
                  placeholder={t('imageGen.composer.customStylePlaceholder')}
                  className={cn(FIELD_BOX, 'w-full focus:outline-none focus-visible:ring-1 focus-visible:ring-brand')}
                />
              </div>
            </div>
          )}
        </div>
      </div>

      {/* 底部固定摘要 + 生成主按钮 */}
      <div className="mt-auto rounded-b-lg border-t-[0.5px] border-hairline bg-panel-foot px-4 py-3">
        <div className="mb-2.5 flex items-center justify-between text-[11px] text-ink-3">
          <span className="truncate">
            {formatUpper} · {qualityLabel}
            {selectedPreset ? ` · ${t(selectedPreset.labelKey)}` : ''}
          </span>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="text-ink-3"
            disabled={!hasCustomDraft && !reading}
            onClick={clearForm}
          >
            {t('imageGen.composer.clearForm')}
          </Button>
        </div>
        <Button type="button" size="lg" className="w-full" disabled={submitting || reading} onClick={onSubmit}>
          <Wand2 className="size-4" aria-hidden="true" />
          {submitting ? t('imageGen.composer.submitting') : t('imageGen.composer.generate')}
          <span className="ml-auto text-[13px] font-normal" aria-hidden="true">→</span>
        </Button>
      </div>
    </Card>
  )
}

function ChevronDownIcon({ open }: { open: boolean }) {
  return <ChevronDown className={cn('size-3.5 transition-transform', open && 'rotate-180')} aria-hidden="true" />
}
