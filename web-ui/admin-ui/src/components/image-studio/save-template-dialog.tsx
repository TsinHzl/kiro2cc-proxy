// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useMemo, useRef, useState } from 'react'
import { Check, ChevronDown, LayoutTemplate, Search, X } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { cn } from '@/lib/utils'
import type { PromptTemplate } from '@/types/image-studio'
import { parseTemplateTags, pickQuickTemplates } from './image-studio-templates'

interface QuickTemplatePickerProps {
  templates: PromptTemplate[]
  selectedTemplateId: number | null
  onSelect: (tpl: PromptTemplate) => void
  onClear: () => void
  disabled?: boolean
}

/** 工作台提示词下方的「选择模板」折叠浮层：搜索本地过滤，最多展示前 12 条。 */
export function QuickTemplatePicker({
  templates,
  selectedTemplateId,
  onSelect,
  onClear,
  disabled,
}: QuickTemplatePickerProps) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const [query, setQuery] = useState('')
  const wrapRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    if (!open) return
    const onDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false)
      }
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false)
    }
    document.addEventListener('mousedown', onDown)
    document.addEventListener('keydown', onKey)
    return () => {
      document.removeEventListener('mousedown', onDown)
      document.removeEventListener('keydown', onKey)
    }
  }, [open])

  const items = useMemo(() => pickQuickTemplates(templates, query, 12), [templates, query])
  const selected = selectedTemplateId ? templates.find((t) => t.id === selectedTemplateId) : undefined

  return (
    <div ref={wrapRef} className="relative flex flex-wrap items-center gap-2">
      <Button
        type="button"
        variant="ghost"
        size="sm"
        className={cn('text-brand hover:text-brand', open && 'bg-brand-soft')}
        disabled={disabled}
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        <LayoutTemplate className="size-3.5" aria-hidden="true" />
        {t('imageGen.composer.selectTemplate')}
        <ChevronDown className={cn('size-3 transition-transform', open && 'rotate-180')} aria-hidden="true" />
      </Button>
      {selected && (
        <span className="inline-flex max-w-full items-center gap-1 rounded-[6px] bg-brand-soft px-2 py-0.5 text-[11px] text-brand">
          <span className="truncate" title={selected.name}>{selected.name}</span>
          <button
            type="button"
            aria-label={t('imageGen.composer.clearSelectedTemplate')}
            title={t('imageGen.composer.clearSelectedTemplate')}
            className="shrink-0 rounded-sm p-0.5 hover:bg-surface-3 focus-visible:outline focus-visible:ring-1 focus-visible:ring-brand"
            onClick={onClear}
          >
            <X className="size-3" aria-hidden="true" />
          </button>
        </span>
      )}

      {open && (
        <div className="absolute left-0 top-full z-30 mt-1.5 w-[min(360px,calc(100vw-3rem))] rounded-[12px] border border-transparent bg-glass-pop p-2.5 shadow-pop">
          <div className="relative mb-2">
            <Search className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-ink-3" aria-hidden="true" />
            <input
              value={query}
              aria-label={t('imageGen.composer.templateSearchPlaceholder')}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t('imageGen.composer.templateSearchPlaceholder')}
              autoFocus
              className="h-[31px] w-full rounded-[7px] border-[0.5px] border-hairline-2 bg-surface-2 pl-8 pr-2.5 text-[12px] text-ink outline-none placeholder:text-ink-3 focus:border-brand"
            />
          </div>
          <div className="max-h-[260px] space-y-1 overflow-y-auto">
            {items.length === 0 ? (
              <div className="px-2 py-6 text-center text-[12px] text-ink-3">{t('imageGen.composer.noTemplates')}</div>
            ) : (
              items.map((tpl) => (
                <button
                  key={tpl.id}
                  type="button"
                  onClick={() => {
                    onSelect(tpl)
                    setOpen(false)
                  }}
                  className={cn(
                    'flex w-full items-start justify-between gap-2 rounded-[7px] px-2.5 py-2 text-left transition-colors hover:bg-surface-3',
                    tpl.id === selectedTemplateId && 'bg-brand-soft'
                  )}
                >
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-[12px] font-medium text-ink">{tpl.name}</span>
                    <span className="mt-0.5 line-clamp-1 block text-[11px] text-ink-3">{tpl.prompt}</span>
                  </span>
                  {tpl.id === selectedTemplateId && <Check className="mt-0.5 size-3.5 shrink-0 text-brand" aria-hidden="true" />}
                </button>
              ))
            )}
          </div>
        </div>
      )}
    </div>
  )
}

export interface SaveTemplatePayload {
  name: string
  tags: string[]
}

interface SaveTemplateDialogProps {
  open: boolean
  initialPrompt: string
  initialTags?: string[]
  saving: boolean
  onClose: () => void
  onSave: (payload: SaveTemplatePayload) => void
}

/** 工作台「存为模板」轻量弹窗：只填名称与标签，生成参数由父组件取当前表单值。 */
export function SaveTemplateDialog({
  open,
  initialPrompt,
  initialTags,
  saving,
  onClose,
  onSave,
}: SaveTemplateDialogProps) {
  const { t } = useTranslation()
  const [name, setName] = useState('')
  const [tagsText, setTagsText] = useState('')

  useEffect(() => {
    if (open) {
      setName('')
      setTagsText((initialTags ?? []).join(', '))
    }
  }, [open, initialTags])

  return (
    <Dialog open={open} onOpenChange={(v) => { if (!v) onClose() }}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{t('imageGen.composer.saveDialogTitle')}</DialogTitle>
          <DialogDescription className="line-clamp-3 text-left text-[12px]">{initialPrompt}</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <div>
            <label className="mb-1.5 block text-[12px] font-medium text-ink-2" htmlFor="save-tpl-name">
              {t('imageGen.composer.templateNameLabel')}
            </label>
            <Input
              id="save-tpl-name"
              value={name}
              maxLength={100}
              onChange={(e) => setName(e.target.value)}
              placeholder={t('imageGen.composer.templateNamePlaceholder')}
            />
          </div>
          <div>
            <label className="mb-1.5 block text-[12px] font-medium text-ink-2" htmlFor="save-tpl-tags">
              {t('imageGen.composer.tagsLabel')}
            </label>
            <Input
              id="save-tpl-tags"
              value={tagsText}
              onChange={(e) => setTagsText(e.target.value)}
              placeholder={t('imageGen.composer.tagsPlaceholder')}
            />
          </div>
        </div>
        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose} disabled={saving}>
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            disabled={saving || !initialPrompt.trim()}
            onClick={() => onSave({ name: name.trim(), tags: parseTemplateTags(tagsText) })}
          >
            {t('common.save')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
