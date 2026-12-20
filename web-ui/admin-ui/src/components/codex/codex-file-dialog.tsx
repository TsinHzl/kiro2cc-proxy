// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useRef, useState } from 'react'
import { FileText, FolderOpen, ShieldCheck, X } from 'lucide-react'
import { CodexIcon } from '@/components/brand-icons'
import { formatFileSize } from '@/components/playground/attachments'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { exportCodexAccounts, importCodexAccounts } from '@/api/codex'
import { parseCodexFiles } from '@/lib/codex-files'
import { toast } from '@/lib/toast'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Segmented } from '@/components/toolbar'
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from '@/components/ui/dialog'
import type { CodexAccount, CodexImportKind } from '@/types/codex'

type Props = {
  mode: 'import' | 'export'
  accounts: CodexAccount[]
  selected: Set<number>
  onClose: () => void
}

function ImportPicker({ files, onChange, busy }: {
  files: File[]
  onChange: (files: File[]) => void
  busy: boolean
}) {
  const { t } = useTranslation()
  const input = useRef<HTMLInputElement>(null)
  const [dragging, setDragging] = useState(false)
  const hasFiles = files.length > 0
  return (
    <div className="space-y-2">
      <Input ref={input} type="file" multiple accept=".json,.txt" className="hidden"
        onChange={e => {
          const next = Array.from(e.currentTarget.files ?? [])
          if (next.length) onChange(next)
          e.currentTarget.value = ''
        }} />
      <div
        onDragOver={e => {
          e.preventDefault()
          if (!busy && e.dataTransfer.types.includes('Files')) setDragging(true)
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={e => {
          e.preventDefault()
          setDragging(false)
          if (!busy && e.dataTransfer.files.length) onChange(Array.from(e.dataTransfer.files))
        }}
      >
        <Button type="button" variant="ghost" onClick={() => input.current?.click()}
          className={`w-full h-auto flex-col gap-1.5 whitespace-normal rounded-lg shadow-hair hover:bg-brand-soft [&>*]:pointer-events-none ${
            dragging ? 'bg-brand-soft ring-1 ring-inset ring-brand' : 'bg-surface-2'
          } ${hasFiles ? 'py-3' : 'py-6'}`}>
          <span className="flex items-center gap-2 text-brand">
            <FolderOpen aria-hidden="true" />
            <span className="font-semibold">{t(hasFiles ? 'codex.replaceFiles' : 'codex.pickFiles')}</span>
            <span className="hidden font-normal text-ink-2 sm:inline">{t('codex.dropFiles')}</span>
          </span>
          <span className="text-[11px] font-normal tabular-nums text-ink-3">{t('codex.fileLimits')}</span>
        </Button>
      </div>
      {hasFiles && <FileListPreview files={files} onChange={onChange} />}
    </div>
  )
}

function FileListPreview({ files, onChange }: { files: File[]; onChange: (files: File[]) => void }) {
  const { t } = useTranslation()
  const size = formatFileSize(files.reduce((sum, file) => sum + file.size, 0))
  return (
    <div className="rounded-lg bg-surface-2 px-3 py-2 text-[11.5px] tabular-nums">
      <p role="status" className="mb-1 font-semibold text-ink-2">
        {t('codex.filesSelected', { count: files.length, size })}
      </p>
      <ul className="max-h-28 overflow-y-auto">
        {files.map((file, index) => (
          <li key={index} className="flex items-center gap-2">
            <FileText aria-hidden="true" className="size-3.5 shrink-0 text-ink-3" />
            <span className="min-w-0 flex-1 truncate" title={file.name}>{file.name}</span>
            <span className="shrink-0 text-ink-3">{formatFileSize(file.size)}</span>
            <Button type="button" variant="ghost" size="icon"
              aria-label={t('codex.removeFile', { name: file.name })}
              onClick={() => onChange(files.filter((_, i) => i !== index))}>
              <X aria-hidden="true" />
            </Button>
          </li>
        ))}
      </ul>
    </div>
  )
}

export function CodexFileDialog({ mode, accounts, selected, onClose }: Props) {
  const { t } = useTranslation()
  const client = useQueryClient()
  const [busy, setBusy] = useState(false)
  const [files, setFiles] = useState<File[]>([])
  const [kind, setKind] = useState<CodexImportKind>('refresh_token')
  const [format, setFormat] = useState<'json' | 'txt'>('json')
  const [scope, setScope] = useState<'healthy' | 'selected'>(selected.size ? 'selected' : 'healthy')
  const importing = mode === 'import'
  const action = t(importing ? 'codex.import' : 'codex.export')
  const healthy = accounts.filter(a => a.status === 'active').map(a => a.id)
  const ids = scope === 'healthy' ? healthy : [...selected]

  async function runImport() {
    const parsed = await parseCodexFiles(files, kind).catch(() => null)
    if (!parsed) {
      toast.error(t('codex.invalidFiles'))
      return
    }
    let success = 0
    let fail = 0
    try {
      for (const [token, type] of parsed.entries) {
        const [result] = await importCodexAccounts(type, [token])
        if (result?.ok) success++
        else fail++
      }
      const message = t('codex.fileResult', { success, fail, duplicates: parsed.duplicates })
      if (fail) toast.warning(message)
      else toast.success(message)
    } catch {
      toast.error(t('codex.interrupted', { success, fail }))
    } finally {
      void client.invalidateQueries({ queryKey: ['codexAccounts'] })
      onClose()
    }
  }

  async function runExport() {
    try {
      const count = await exportCodexAccounts(ids, scope === 'healthy', format)
      if (!count) toast.warning(t('codex.noExport', { count: ids.length }))
      else {
        toast.success(t('codex.exportResult', { count, skipped: ids.length - count }))
        onClose()
      }
    } catch {
      toast.error(t('codex.exportError'))
    }
  }

  async function submit() {
    if (busy) return
    setBusy(true)
    try {
      if (importing) await runImport()
      else await runExport()
    } finally {
      setBusy(false)
    }
  }

  return (
    <Dialog open onOpenChange={open => { if (!open && !busy) onClose() }}>
      <DialogContent className={importing ? 'max-h-[90dvh] overflow-y-auto sm:max-w-lg' : 'sm:max-w-md'}>
        <DialogHeader className={importing ? 'text-left' : undefined}>
          <DialogTitle className={importing ? 'flex items-center gap-2.5 pr-6' : undefined}>
            {importing && <CodexIcon className="size-8 shrink-0 rounded-lg shadow-hair" />}
            {t(importing ? 'codex.fileImport' : 'codex.fileExport')}
          </DialogTitle>
          <DialogDescription>{t(importing ? 'codex.fileHint' : 'codex.exportHint')}</DialogDescription>
        </DialogHeader>
        <fieldset disabled={busy} className="min-w-0 space-y-3">
          {importing ? (
            <>
              <ImportPicker files={files} onChange={setFiles} busy={busy} />
              <div className="grid grid-cols-[auto_1fr] items-start gap-x-2.5 gap-y-1.5 text-[11.5px] text-ink-2">
                <span className="font-mono font-semibold text-ink">JSON</span>
                <span>{t('codex.jsonGuide')}</span>
                <span className="font-mono font-semibold text-ink">TXT</span>
                <span>{t('codex.txtGuide')}</span>
              </div>
              {files.some(f => /\.txt$/i.test(f.name)) && (
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[12px] font-medium">{t('codex.txtType')}</span>
                  <Segmented<CodexImportKind> value={kind} onChange={setKind} groupLabel={t('codex.txtType')}
                    options={[
                      { key: 'refresh_token', label: t('codex.modeRefreshToken') },
                      { key: 'access_token', label: t('codex.modeAccessToken') },
                    ]} />
                </div>
              )}
            </>
          ) : (
            <>
              <Segmented value={scope} onChange={setScope} groupLabel={t('codex.exportScope')}
                options={[
                  { key: 'healthy', label: t('codex.healthyAccounts'), count: healthy.length },
                  { key: 'selected', label: t('codex.selectedAccounts'), count: selected.size },
                ]} />
              <Segmented value={format} onChange={setFormat} groupLabel={t('codex.exportFormat')}
                options={[{ key: 'json', label: 'JSON' }, { key: 'txt', label: 'TXT' }]} />
            </>
          )}
          {importing ? (
            <p className="flex items-start gap-2 rounded-lg bg-warn-soft px-3 py-2 text-[11.5px] leading-relaxed text-warn">
              <ShieldCheck aria-hidden="true" className="mt-0.5 size-3.5 shrink-0" />
              {t('codex.fileWarning')}
            </p>
          ) : (
            <p className="text-[11.5px] text-danger">{t('codex.fileWarning')}</p>
          )}
        </fieldset>
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={onClose}>{t('common.cancel')}</Button>
          <Button disabled={busy || !(importing ? files.length : ids.length)} onClick={submit}>
            {busy ? t('common.loading') : action}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
