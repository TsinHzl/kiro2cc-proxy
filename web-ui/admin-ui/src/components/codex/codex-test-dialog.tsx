// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect } from 'react'
import { useTranslation } from 'react-i18next'
import { CheckCircle2, Plug, RefreshCw, XCircle } from 'lucide-react'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { useTestCodexAccount } from '@/hooks/use-codex'
import { extractErrorMessage } from '@/lib/utils'

interface CodexTestDialogProps {
  /** 要测试的账号 ID；null 时弹窗关闭 */
  accountId: number | null
  onClose: () => void
}

/** 测试连接：经指定账号发一条最小对话请求，展示结果与耗时 */
export function CodexTestDialog({ accountId, onClose }: CodexTestDialogProps) {
  const { t } = useTranslation()
  const test = useTestCodexAccount()
  const { mutate, reset } = test

  useEffect(() => {
    if (accountId === null) {
      reset()
      return
    }
    mutate({ id: accountId })
  }, [accountId, mutate, reset])

  const result = test.data
  return (
    <Dialog open={accountId !== null} onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <div className="flex items-center gap-2.5">
            <span className="grid size-[34px] shrink-0 place-items-center rounded-[9px] bg-brand-soft text-brand">
              <Plug className="size-4" aria-hidden="true" />
            </span>
            <DialogTitle>{t('credentials.testConnection')}</DialogTitle>
          </div>
          <DialogDescription>{t('codex.testDesc')}</DialogDescription>
        </DialogHeader>

        <div className="min-h-16 text-[12.5px]">
          {test.isPending && (
            <div className="flex items-center gap-2 text-ink-2">
              <RefreshCw className="size-3.5 animate-spin" aria-hidden="true" />
              {t('codex.testing')}
            </div>
          )}
          {test.isError && (
            <div className="flex items-start gap-2 text-danger">
              <XCircle className="mt-0.5 size-4 flex-none" aria-hidden="true" />
              <span className="break-all">{extractErrorMessage(test.error)}</span>
            </div>
          )}
          {result && (
            <div className={`flex items-start gap-2 ${result.success ? 'text-ok' : 'text-danger'}`}>
              {result.success ? (
                <CheckCircle2 className="mt-0.5 size-4 flex-none" aria-hidden="true" />
              ) : (
                <XCircle className="mt-0.5 size-4 flex-none" aria-hidden="true" />
              )}
              <div className="min-w-0">
                <div className="font-semibold">
                  {t(result.success ? 'codex.testOk' : 'codex.testFailed', { ms: result.latencyMs })}
                </div>
                <div className="mt-1 font-mono text-[11px] text-ink-2">{result.model}</div>
                {result.message && <div className="mt-1 break-all text-ink-2">{result.message}</div>}
              </div>
            </div>
          )}
        </div>

        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose}>
            {t('common.close')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
