import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { FileText, Plus, RefreshCw } from 'lucide-react'
import { getSystemPrompts, updateSystemPrompts, type SystemPrompt } from '@/api/credentials'
import { useApiKeys } from '@/hooks/use-credentials'
import { useWindowScrolled } from '@/hooks/use-window-scrolled'
import { toast } from '@/lib/toast'
import { cn } from '@/lib/utils'
import { PageHead } from './page-head'
import { PANEL, PANEL_TITLE } from './table-kit'
import { Button } from './ui/button'
import { confirmDialog } from './ui/confirm-dialog'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from './ui/dialog'
import { FIELD_BOX, Input } from './ui/input'
import { Select } from './ui/select'

type Draft = SystemPrompt & { id?: string; template?: string }
const blank = { name: '', text: '' }
const queryKey = ['systemPromptPresets']

function TemplatePicker({ draft, disabled, onChange }: {
  draft: Draft
  disabled: boolean
  onChange: (draft: Draft) => void
}) {
  const { t } = useTranslation()
  const templates = t('prompts.templates', { returnObjects: true }) as Record<string, SystemPrompt>

  const choose = async (id: string) => {
    const original = templates[draft.template ?? ''] ?? blank
    const changed = draft.name !== original.name || draft.text !== original.text
    if (changed && !(await confirmDialog(t('prompts.replaceDraft')))) return
    onChange({ ...(templates[id] ?? blank), template: id })
  }

  return (
    <label className="grid min-w-0 gap-1.5 text-[12px] text-ink-2">
      {t('prompts.template')}
      <Select value={draft.template ?? ''} disabled={disabled} onChange={e => void choose(e.target.value)}>
        <option value="">{t('prompts.custom')}</option>
        {Object.entries(templates).map(([id, item]) => (
          <option key={id} value={id}>{item.name}</option>
        ))}
      </Select>
    </label>
  )
}

export function SystemPromptsPage({ onBack }: { onBack: () => void }) {
  const { t } = useTranslation()
  const scrolled = useWindowScrolled()
  const client = useQueryClient()
  const keys = useApiKeys()
  const library = useQuery({ queryKey, queryFn: getSystemPrompts })
  const [draft, setDraft] = useState<Draft | null>(null)
  const { mutate, isPending } = useMutation({
    mutationFn: updateSystemPrompts,
    onSuccess: async (saved) => {
      await client.cancelQueries({ queryKey })
      client.setQueryData(queryKey, saved)
      setDraft(null)
      toast.success(t('prompts.saved'))
    },
    onError: (error) => {
      const status = (error as { response?: { status?: number } }).response?.status
      toast.error(t(status === 409 ? 'prompts.inUse' : status === 400 ? 'prompts.invalid' : 'prompts.failed'))
      void library.refetch()
    },
  })
  const entries = Object.entries(library.data?.presets ?? {}).sort(([, a], [, b]) => a.name.localeCompare(b.name))
  const bindings = library.data?.bindings ?? {}
  const usage = new Map<string, number>()
  for (const key of keys.data ?? []) {
    const id = bindings[key.id]
    if (id) usage.set(id, (usage.get(id) ?? 0) + 1)
  }
  const busy = isPending || library.isFetching

  return (
    <>
      <div data-scrolled={scrolled ? '' : undefined}
        className="sticky top-0 max-md:top-12 z-20 -mx-9 max-md:-mx-3.5 -mt-7 max-md:mt-0 bg-sticky-canvas px-9 max-md:px-3.5 pb-3 pt-7 max-md:pt-3">
        <PageHead crumb={[t('settings.title'), t('prompts.title')]} title={t('prompts.title')} onBack={onBack}
          actions={<Button disabled={busy || !library.data} onClick={() => setDraft(blank)}>
            <Plus aria-hidden="true" />{t('prompts.new')}
          </Button>} />
      </div>
      {library.isError || keys.isError ? (
        <Button variant="outline" onClick={() => { void library.refetch(); void keys.refetch() }}>
          {t('common.loadFailed')} · {t('common.retry')}
        </Button>
      ) : !library.data || !keys.data ? (
        <RefreshCw className="size-4 animate-spin text-ink-3" aria-label={t('common.loading')} />
      ) : (
        <div className="grid gap-5 text-[12px] text-ink-2">
          <p className="rounded-lg bg-warn-soft px-4 py-3 text-warn">{t('prompts.warning')}</p>
          <section>
            <h2 className={PANEL_TITLE}>{t('prompts.library')}</h2>
            <div className={`${PANEL} grid gap-2 p-3`}>
              {!entries.length && <p className="p-3">{t('prompts.empty')}</p>}
              {entries.map(([id, preset]) => {
                const used = usage.get(id) ?? 0
                return (
                  <div key={id} className="flex flex-wrap items-center gap-2 rounded-lg bg-surface-2 p-3">
                    <FileText aria-hidden="true" className="size-4 text-brand" />
                    <div className="min-w-0 flex-1">
                      <h3 className="truncate font-semibold text-ink" title={preset.name}>{preset.name}</h3>
                      <p className="tabular-nums text-ink-3">{t('prompts.used', { total: used })}</p>
                    </div>
                    <Button size="sm" variant="outline" disabled={busy} onClick={() => setDraft({ id, ...preset })}>
                      {t('common.edit')}
                    </Button>
                    <Button size="sm" variant="destructive" disabled={busy || used > 0}
                      title={used ? t('prompts.inUse') : undefined}
                      onClick={async () => {
                        if (await confirmDialog(t('prompts.remove', { name: preset.name }))) mutate({ action: 'delete', id })
                      }}>{t('common.delete')}</Button>
                  </div>
                )
              })}
            </div>
          </section>
          <section>
            <h2 className={PANEL_TITLE}>{t('prompts.assign')}</h2>
            <div className={`${PANEL} grid gap-3 p-4`}>
              <p>{t('prompts.hint')}</p>
              {!keys.data.length && <p>{t('prompts.noKeys')}</p>}
              {keys.data.map(key => (
                <label key={key.id} className="grid items-center gap-2 sm:grid-cols-2">
                  <span className="truncate font-medium tabular-nums text-ink" title={key.name}>#{key.id} · {key.name}</span>
                  <Select disabled={busy} value={bindings[key.id] ?? ''}
                    onChange={e => mutate({ action: 'bind', keyId: key.id, presetId: e.target.value || null })}>
                    <option value="">{t('prompts.default')}</option>
                    {entries.map(([id, preset]) => <option key={id} value={id}>{preset.name}</option>)}
                  </Select>
                </label>
              ))}
            </div>
          </section>
        </div>
      )}
      <Dialog open={!!draft} onOpenChange={open => { if (!open && !isPending) setDraft(null) }}>
        {draft && <DialogContent className="max-h-[90dvh] max-w-2xl overflow-y-auto">
          <DialogHeader>
            <DialogTitle>{t(draft.id ? 'prompts.edit' : 'prompts.new')}</DialogTitle>
            <DialogDescription>{t(draft.id ? 'prompts.editHint' : 'prompts.newHint')}</DialogDescription>
          </DialogHeader>
          {!draft.id && <TemplatePicker draft={draft} disabled={isPending} onChange={setDraft} />}
          <label className="grid gap-1.5 text-[12px] text-ink-2">
            {t('prompts.name')}
            <Input value={draft.name} disabled={isPending} onChange={e => setDraft({ ...draft, name: e.target.value })} />
          </label>
          <label className="grid gap-1.5 text-[12px] text-ink-2">
            {t('prompts.text')}
            <textarea className={cn(FIELD_BOX, 'h-[34dvh] min-h-36 w-full resize-y py-2 font-mono focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-brand')}
              value={draft.text} disabled={isPending} onChange={e => setDraft({ ...draft, text: e.target.value })} />
          </label>
          <DialogFooter className="gap-2">
            <Button variant="outline" disabled={isPending} onClick={() => setDraft(null)}>{t('common.cancel')}</Button>
            <Button disabled={busy || !draft.name.trim() || !draft.text.trim()} onClick={() => {
              const { id, name, text } = draft
              mutate(id ? { action: 'edit', id, name, text } : { action: 'create', name, text })
            }}>{t('common.save')}</Button>
          </DialogFooter>
        </DialogContent>}
      </Dialog>
    </>
  )
}
