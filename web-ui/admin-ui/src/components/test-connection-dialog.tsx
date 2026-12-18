// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { CheckCircle2, Loader2, Play, X, XCircle } from 'lucide-react'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Select } from '@/components/ui/select'
import { useCredentialModels } from '@/hooks/use-credentials'
import { streamCredentialTest } from '@/api/credentials'
import type { TestConnectionEvent } from '@/lib/test-connection'
import { AUTO_MODEL_ID } from '@/lib/model-family'
import { cn, parseError } from '@/lib/utils'

interface TestConnectionDialogProps {
  credentialId: number | null
  open: boolean
  onOpenChange: (open: boolean) => void
}

/** 账号测连弹窗：模型可切换，输出逐字流式展示，底部给出耗时 / 首字延迟 / credits */
export function TestConnectionDialog({
  credentialId,
  open,
  onOpenChange,
}: TestConnectionDialogProps) {
  const { t } = useTranslation()
  // 只在打开时拉模型列表，避免列表页对每个账号都打一次上游
  const { data, error: modelsError } = useCredentialModels(open ? credentialId : null)
  const [model, setModel] = useState('')
  const [output, setOutput] = useState('')
  const [running, setRunning] = useState(false)
  const [error, setError] = useState('')
  const [metrics, setMetrics] = useState<TestConnectionEvent | null>(null)
  const abortRef = useRef<AbortController | null>(null)

  // 结果状态：成功 / 失败必须有显式标识，不能只靠输出文本与耗时让人推断
  const status: 'idle' | 'running' | 'success' | 'failed' = (() => {
    if (running) return 'running'
    if (error !== '') return 'failed'
    if (!metrics) return 'idle'
    return metrics.ok === false ? 'failed' : 'success'
  })()

  // 模型列表到达后默认选第一个真实模型（auto 是本代理伪模型，不能用于测连）
  useEffect(() => {
    if (model !== '' || !data) return
    // 只有 auto 时不回退：没有真实模型就保持按钮禁用，避免必然失败的测试
    const first = data.data.find((item) => item.id !== AUTO_MODEL_ID)
    if (first) setModel(first.id)
  }, [data, model])

  // 关闭弹窗时中止在途请求，避免后台继续消耗 credits
  useEffect(() => {
    if (open) return
    abortRef.current?.abort()
    abortRef.current = null
    setRunning(false)
  }, [open])

  // 卸载时同样中止
  useEffect(() => () => abortRef.current?.abort(), [])

  const run = async () => {
    if (credentialId === null || model === '') return
    setRunning(true)
    setOutput('')
    setError('')
    setMetrics(null)
    const controller = new AbortController()
    abortRef.current = controller
    try {
      await streamCredentialTest(credentialId, model, {
        signal: controller.signal,
        onEvent: (event) => {
          if (event.event === 'delta') setOutput((prev) => prev + (event.text ?? ''))
          else if (event.event === 'done') setMetrics(event)
          else if (event.event === 'error') {
            setError(event.text ?? t('credentials.testConnectionFailed'))
          }
        },
      })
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

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t('credentials.testConnectionTitle', { id: credentialId })}</DialogTitle>
        </DialogHeader>

        <div className="flex items-center gap-2">
          <Select
            className="flex-1"
            value={model}
            disabled={running}
            onChange={(e) => {
              setModel(e.target.value)
              // 换模型后旧结果已无意义，清空避免误读
              setOutput('')
              setError('')
              setMetrics(null)
            }}
            aria-label={t('credentials.testConnectionModelLabel')}
          >
            {/* auto 是本代理的智能路由伪模型，上游没有对应 ID，选中必然失败 */}
            {(data?.data ?? [])
              .filter((item) => item.id !== AUTO_MODEL_ID)
              .map((item) => (
                <option key={item.id} value={item.id}>
                  {item.display_name || item.id}
                </option>
              ))}
          </Select>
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
              : t('credentials.testConnectionIdle'))}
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

        {metrics && (
          <div className="flex flex-wrap gap-3 text-[11px] text-ink-3">
            <span>{t('credentials.testConnectionDuration', { ms: metrics.durationMs ?? 0 })}</span>
            {metrics.firstTokenMs != null && (
              <span>
                {t('credentials.testConnectionFirstToken', { ms: metrics.firstTokenMs })}
              </span>
            )}
            {metrics.credits != null && (
              <span>
                {t('credentials.testConnectionCredits', { credits: metrics.credits.toFixed(4) })}
              </span>
            )}
          </div>
        )}

        <div className="flex justify-end gap-2">
          {running && (
            <Button type="button" variant="outline" onClick={() => abortRef.current?.abort()}>
              <X className="size-[14px]" />
              {t('credentials.testConnectionCancel')}
            </Button>
          )}
          <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
            {t('common.close')}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}
