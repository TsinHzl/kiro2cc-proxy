// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { CheckCircle2, Loader2, Play, Plug, X, XCircle } from 'lucide-react'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Select } from '@/components/ui/select'
import { useCodexAccountSupportedModels, useTestCodexAccount } from '@/hooks/use-codex'
import { cn, parseError } from '@/lib/utils'
import type { CodexTestResult } from '@/types/codex'

interface CodexTestDialogProps {
  /** 要测试的账号 ID；null 时弹窗关闭 */
  accountId: number | null
  onClose: () => void
}

/** 测试连接：选择该账号支持的模型后发一条最小对话请求，展示结果与耗时 */
export function CodexTestDialog({ accountId, onClose }: CodexTestDialogProps) {
  const { t } = useTranslation()
  const {
    data: modelsData,
    error: modelsError,
    isPending: modelsPending,
  } = useCodexAccountSupportedModels(accountId)
  const test = useTestCodexAccount()
  const { mutateAsync, reset } = test
  const [selectedModel, setSelectedModel] = useState('')
  const [output, setOutput] = useState('')
  const [running, setRunning] = useState(false)
  const [error, setError] = useState('')
  const [result, setResult] = useState<CodexTestResult | null>(null)
  const abortRef = useRef<AbortController | null>(null)

  const models = modelsData?.data ?? []
  // 只保存手选值；用于显示、按钮判断与提交的 model 一律从当前清单派生（默认选首项，旧选择不在清单时自动回落）
  const model = models.some((item) => item.id === selectedModel)
    ? selectedModel
    : (models[0]?.id ?? '')

  // 结果状态：成功 / 失败必须有显式标识，不能只靠输出文本与耗时让人推断
  const status: 'idle' | 'running' | 'success' | 'failed' = (() => {
    if (running) return 'running'
    if (error !== '') return 'failed'
    if (!result) return 'idle'
    return result.success ? 'success' : 'failed'
  })()

  // 切换账号或关闭弹窗时中止在途测试并清空上一账号的状态
  useEffect(() => {
    abortRef.current?.abort()
    abortRef.current = null
    setSelectedModel('')
    setOutput('')
    setRunning(false)
    setError('')
    setResult(null)
    if (accountId === null) reset()
  }, [accountId, reset])

  // 卸载时同样中止
  useEffect(() => () => abortRef.current?.abort(), [])

  const run = async () => {
    if (accountId === null || model === '') return
    setRunning(true)
    setOutput('')
    setError('')
    setResult(null)
    const controller = new AbortController()
    abortRef.current = controller
    try {
      const data = await mutateAsync({ id: accountId, model, signal: controller.signal })
      if (controller.signal.aborted) return
      setResult(data)
      setOutput(data.message ?? '')
    } catch (e) {
      // 主动中止不是错误，不展示
      if (!controller.signal.aborted) setError(parseError(e).title)
    } finally {
      // 只由当前控制器收尾：旧请求被中止后若已发起新请求，不能把新请求打回非运行态
      if (abortRef.current === controller) {
        abortRef.current = null
        setRunning(false)
      }
    }
  }

  const idleText = !modelsData
    ? t('common.loading')
    : models.length === 0
      ? t('models.noneSupported')
      : t('credentials.testConnectionIdle')

  return (
    <Dialog open={accountId !== null} onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <div className="flex items-center gap-2.5">
            <span className="grid size-[34px] shrink-0 place-items-center rounded-[9px] bg-brand-soft text-brand">
              <Plug className="size-4" aria-hidden="true" />
            </span>
            <DialogTitle>{t('credentials.testConnection')}</DialogTitle>
          </div>
          <DialogDescription>{t('codex.testDesc')}</DialogDescription>
        </DialogHeader>

        <div className="flex items-center gap-2">
          {/* Select 的 className 只落在内层 <select>，撑满一行由外层 flex item 承担 */}
          <div className="min-w-0 flex-1">
            <Select
              value={model}
              disabled={running}
              onChange={(e) => {
                setSelectedModel(e.target.value)
                // 换模型后旧结果已无意义，清空避免误读
                setOutput('')
                setError('')
                setResult(null)
              }}
              aria-label={t('credentials.testConnectionModelLabel')}
            >
              {/* 清单未返回或为空时给出占位，避免「空下拉 + 禁用按钮」且无任何说明 */}
              {models.length === 0 && !modelsError && (
                <option value="" disabled>
                  {modelsPending ? t('common.loading') : t('models.noneSupported')}
                </option>
              )}
              {models.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.display_name || item.id}
                </option>
              ))}
            </Select>
          </div>
          <Button type="button" onClick={() => void run()} disabled={running || model === ''}>
            {running ? (
              <Loader2 className="size-[14px] animate-spin" />
            ) : (
              <Play className="size-[14px]" />
            )}
            {running
              ? t('credentials.testConnectionRunning')
              : t('credentials.testConnectionStart')}
          </Button>
        </div>

        {modelsError && (
          <div role="alert" className="rounded-[8px] bg-danger-soft p-3 text-[12px] text-danger">
            {parseError(modelsError).title}
          </div>
        )}

        <div className="max-h-[320px] min-h-[120px] overflow-y-auto whitespace-pre-wrap rounded-[8px] bg-surface-3 p-3 text-[12px] leading-[1.6] text-ink">
          {output ||
            (running
              ? t('credentials.testConnectionWaiting')
              : result
                ? t(
                    result.success
                      ? 'credentials.testConnectionSuccess'
                      : 'credentials.testConnectionFailed',
                  )
                : modelsError
                  ? null
                  : idleText)}
        </div>

        {status !== 'idle' && (
          <div
            role="status"
            className={cn(
              'flex items-center gap-[6px] rounded-[8px] px-3 py-2 text-[12px] font-medium',
              status === 'running' && 'bg-brand-soft text-brand',
              status === 'success' && 'bg-ok-soft text-ok',
              status === 'failed' && 'bg-danger-soft text-danger'
            )}
          >
            {status === 'running' && <Loader2 className="size-[13px] animate-spin" />}
            {status === 'success' && <CheckCircle2 className="size-[13px]" />}
            {status === 'failed' && <XCircle className="size-[13px]" />}
            {status === 'running' && t('credentials.testConnectionRunning')}
            {status === 'success' && t('credentials.testConnectionSuccess')}
            {status === 'failed' && t('credentials.testConnectionFailed')}
          </div>
        )}

        {error !== '' && (
          <div className="rounded-[8px] bg-danger-soft p-3 text-[12px] text-danger">{error}</div>
        )}

        {result && (
          <div className="flex flex-wrap gap-3 text-[11px] text-ink-3">
            <span className="font-mono">{result.model}</span>
            <span>{t('credentials.testConnectionDuration', { ms: result.latencyMs })}</span>
          </div>
        )}

        <DialogFooter>
          {running && (
            <Button
              type="button"
              variant="outline"
              onClick={() => {
                abortRef.current?.abort()
                abortRef.current = null
                setRunning(false)
              }}
            >
              <X className="size-[14px]" />
              {t('credentials.testConnectionCancel')}
            </Button>
          )}
          <Button type="button" variant="outline" onClick={onClose}>
            {t('common.close')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
