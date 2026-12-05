// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Download } from 'lucide-react'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { DataCheckbox } from '@/components/table-kit'
import { Button } from '@/components/ui/button'
import { toast } from '@/lib/toast'
import { exportCredentials } from '@/api/credentials'
import { extractErrorMessage } from '@/lib/utils'
import type { CredentialStatusItem } from '@/types/api'

interface ExportAccountsDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  credentials: CredentialStatusItem[]
}

/** 导出账号弹窗：默认全选，导出为格式化 KAM JSON */
export function ExportAccountsDialog({ open, onOpenChange, credentials }: ExportAccountsDialogProps) {
  const { t } = useTranslation()
  const [selected, setSelected] = useState<Set<number>>(new Set())
  const [exporting, setExporting] = useState(false)
  const wasOpenRef = useRef(false)

  // 仅在弹窗由关到开时重置为全选：打开期间的列表刷新不覆盖用户的手动选择
  useEffect(() => {
    if (open && !wasOpenRef.current) {
      setSelected(new Set(credentials.map(c => c.id)))
    }
    wasOpenRef.current = open
  }, [open, credentials])

  const sorted = useMemo(() => [...credentials].sort((a, b) => a.id - b.id), [credentials])
  const allSelected = credentials.length > 0 && credentials.every(c => selected.has(c.id))
  const someSelected = !allSelected && credentials.some(c => selected.has(c.id))

  const toggle = (id: number) => {
    setSelected(prev => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  const toggleAll = () => {
    setSelected(allSelected ? new Set() : new Set(credentials.map(c => c.id)))
  }

  const handleExport = async () => {
    if (selected.size === 0) return
    setExporting(true)
    try {
      await exportCredentials(Array.from(selected))
      toast.success(t('credentials.toastExportSuccess', { count: selected.size }))
      onOpenChange(false)
    } catch (error) {
      toast.error(t('credentials.toastExportFailed', { message: extractErrorMessage(error) }))
    } finally {
      setExporting(false)
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('credentials.exportDialogTitle')}</DialogTitle>
          <DialogDescription>{t('credentials.exportDialogDesc')}</DialogDescription>
          <p className="text-[11.5px] text-danger">{t('credentials.exportSensitiveHint')}</p>
        </DialogHeader>

        <div className="flex items-center justify-between gap-3 border-b border-hairline pb-2">
          <span className="flex items-center gap-2 text-[12px] font-medium text-ink-2">
            <DataCheckbox
              checked={allSelected}
              indeterminate={someSelected}
              disabled={credentials.length === 0}
              onToggle={toggleAll}
              label={t('credentials.exportSelectAll')}
            />
            {t('credentials.exportSelectAll')}
          </span>
          <span className="font-mono text-[11.5px] tabular-nums text-ink-3">
            {t('credentials.exportSelectedCount', { selected: selected.size, total: credentials.length })}
          </span>
        </div>

        <div className="max-h-[46vh] overflow-y-auto">
          {sorted.length === 0 ? (
            <p className="py-6 text-center text-[12px] text-ink-3">{t('credentials.exportEmpty')}</p>
          ) : (
            sorted.map(c => (
              <div
                key={c.id}
                className="flex items-center gap-2.5 rounded-[6px] px-1 py-1.5 hover:bg-surface-3/60"
              >
                <DataCheckbox
                  checked={selected.has(c.id)}
                  onToggle={() => toggle(c.id)}
                  label={t('credentials.selectRow', {
                    name: c.nickname || c.email || t('credentials.accountFallbackName', { id: c.id }),
                  })}
                />
                <span className="min-w-0 flex-1 truncate text-[12.5px] font-medium text-ink">
                  {c.nickname || c.email || t('credentials.accountFallbackName', { id: c.id })}
                </span>
                <span className="max-w-[45%] truncate font-mono text-[10.5px] text-ink-3">
                  {c.email || '—'}
                </span>
                <span className="flex-none font-mono text-[10px] text-ink-3">#{c.id}</span>
              </div>
            ))
          )}
        </div>

        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)} disabled={exporting}>
            {t('common.cancel')}
          </Button>
          <Button onClick={handleExport} disabled={exporting || selected.size === 0}>
            <Download className="size-3.5" />
            {t('credentials.exportSubmit')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
