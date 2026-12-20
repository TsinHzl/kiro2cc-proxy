// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState } from 'react'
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
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t(importing ? 'codex.fileImport' : 'codex.fileExport')}</DialogTitle>
          <DialogDescription>{t(importing ? 'codex.fileHint' : 'codex.exportHint')}</DialogDescription>
        </DialogHeader>
        <fieldset disabled={busy} className="min-w-0 space-y-3">
          {importing ? (
            <>
              <Input type="file" multiple accept=".json,.txt" aria-label={action}
                onChange={e => setFiles(Array.from(e.target.files ?? []))} />
              {files.some(f => /\.txt$/i.test(f.name)) && (
                <Segmented<CodexImportKind> value={kind} onChange={setKind} groupLabel={t('codex.txtType')}
                  options={[
                    { key: 'refresh_token', label: t('codex.modeRefreshToken') },
                    { key: 'access_token', label: t('codex.modeAccessToken') },
                  ]} />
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
          <p className="text-[11.5px] text-danger">{t('codex.fileWarning')}</p>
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
