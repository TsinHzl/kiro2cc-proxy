// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { ExternalLink, KeyRound, RefreshCw, UserRoundPlus } from 'lucide-react'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { COPY_BTN_BESIDE_TEXT, CopyButton } from '@/components/copy-button'
import { Select } from '@/components/ui/select'
import { Field, Section } from '@/components/credential-form-kit'
import { pollKiroDeviceLogin, startKiroDeviceLogin } from '@/api/credentials'
import { nextDelay, resolveExpiresAtMs, shouldStop } from '@/lib/device-poll'
import { toast } from '@/lib/toast'
import { extractErrorMessage } from '@/lib/utils'
import type { StartKiroDeviceLoginResponse } from '@/types/api'

interface KiroDeviceLoginDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
}

type DeviceKind = 'builder' | 'enterprise'

/** Kiro 设备码登录：申请设备码 → 展示 userCode → 轮询直到批准 */
export function KiroDeviceLoginDialog({ open, onOpenChange }: KiroDeviceLoginDialogProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [kind, setKind] = useState<DeviceKind>('builder')
  const [startUrl, setStartUrl] = useState('')
  const [region, setRegion] = useState('us-east-1')
  const [pending, setPending] = useState<StartKiroDeviceLoginResponse | null>(null)
  const [busy, setBusy] = useState(false)
  // 同步锁：防止 busy 尚未渲染时双击并发发起两次 start
  const startLockRef = useRef(false)
  // 代际计数：每次 reset（关闭/重开）自增，请求返回时比对，
  // 丢弃「上一轮打开」遗留的迟到结果，避免覆盖新会话或提前释放锁
  const epochRef = useRef(0)

  const reset = () => {
    epochRef.current += 1
    setKind('builder')
    setStartUrl('')
    setRegion('us-east-1')
    setPending(null)
    setBusy(false)
    startLockRef.current = false
  }

  const handleOpenChange = (next: boolean) => {
    if (!next) reset()
    onOpenChange(next)
  }

  // 轮询：cancelled 为 effect 局部变量，每次会话独立，
  // 旧会话的 in-flight 响应不会影响新会话，也不会在关闭后继续调度
  useEffect(() => {
    if (!pending || !open) return
    let cancelled = false
    let timer: ReturnType<typeof setTimeout> | undefined
    const expiresAtMs = resolveExpiresAtMs(pending.expiresAt, Date.now())

    const tick = async () => {
      if (cancelled) return
      if (shouldStop(Date.now(), expiresAtMs)) {
        toast.error(t('credentials.kiroDeviceExpired'))
        setPending(null)
        return
      }
      try {
        const resp = await pollKiroDeviceLogin({ session: pending.session })
        if (cancelled) return
        if (resp.status === 'completed') {
          toast.success(resp.message ?? t('credentials.kiroLoginDone'))
          queryClient.invalidateQueries({ queryKey: ['credentials'] })
          handleOpenChange(false)
          return
        }
        timer = setTimeout(tick, nextDelay(resp.interval, resp.slowDown) * 1000)
      } catch (error) {
        if (cancelled) return
        toast.error(extractErrorMessage(error))
        setPending(null)
      }
    }

    timer = setTimeout(tick, nextDelay(pending.interval, false) * 1000)
    return () => {
      cancelled = true
      if (timer) clearTimeout(timer)
    }
    // handleOpenChange / queryClient 在组件生命周期内稳定；open 参与依赖是为了
    // 在父组件直接置 open=false（不经 onOpenChange）时也能停止轮询
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pending, open])

  const canStart = kind === 'builder' || startUrl.trim().length > 0

  const handleStart = async () => {
    if (startLockRef.current) return
    startLockRef.current = true
    const epoch = ++epochRef.current
    setBusy(true)
    try {
      const next = await startKiroDeviceLogin({
        startUrl: kind === 'enterprise' ? startUrl.trim() : undefined,
        region: region.trim() || undefined,
      })
      // 关闭或重新打开过弹窗：丢弃本轮迟到结果
      if (epoch !== epochRef.current) return
      setPending(next)
      if (next.verificationUriComplete) {
        window.open(next.verificationUriComplete, '_blank', 'noopener,noreferrer')
      }
    } catch (error) {
      if (epoch === epochRef.current) toast.error(extractErrorMessage(error))
    } finally {
      // 仅当代际未变时才复位，避免旧请求提前释放新请求的锁与 loading
      if (epoch === epochRef.current) {
        startLockRef.current = false
        setBusy(false)
      }
    }
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <div className="flex items-center gap-2.5">
            <span className="grid size-[34px] shrink-0 place-items-center rounded-[9px] bg-brand-soft text-brand">
              <UserRoundPlus className="size-4" aria-hidden="true" />
            </span>
            <DialogTitle>{t('credentials.kiroDeviceDialogTitle')}</DialogTitle>
          </div>
          <DialogDescription>{t('credentials.kiroDeviceHint')}</DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          <Section icon={KeyRound} title={t('credentials.kiroDeviceStepType')}>
            <Field label={t('credentials.kiroDeviceTypeLabel')} htmlFor="kiro-device-kind">
              <Select
                id="kiro-device-kind"
                value={kind}
                onChange={(e) => setKind(e.target.value as DeviceKind)}
                disabled={busy || !!pending}
              >
                <option value="builder">{t('credentials.kiroDeviceTypeBuilder')}</option>
                <option value="enterprise">{t('credentials.kiroDeviceTypeEnterprise')}</option>
              </Select>
            </Field>

            {kind === 'enterprise' && (
              <>
                <Field label={t('credentials.kiroDeviceStartUrl')} htmlFor="kiro-start-url" required>
                  <Input
                    id="kiro-start-url"
                    placeholder="https://d-xxxxxxxxxx.awsapps.com/start"
                    value={startUrl}
                    onChange={(e) => setStartUrl(e.target.value)}
                    disabled={busy || !!pending}
                  />
                </Field>
                <Field label={t('credentials.kiroDeviceRegion')} htmlFor="kiro-region">
                  <Input
                    id="kiro-region"
                    placeholder="us-east-1"
                    value={region}
                    onChange={(e) => setRegion(e.target.value)}
                    disabled={busy || !!pending}
                  />
                </Field>
              </>
            )}
          </Section>

          {!pending && (
            <Button type="button" className="w-full" onClick={handleStart} disabled={busy || !canStart}>
              {busy ? (
                <RefreshCw className="size-3.5 animate-spin" aria-hidden="true" />
              ) : (
                <KeyRound className="size-3.5" aria-hidden="true" />
              )}
              {t('credentials.kiroDeviceStart')}
            </Button>
          )}

          {pending && (
            <Section icon={ExternalLink} title={t('credentials.kiroDeviceWaiting')}>
              <div className="rounded-lg border-[0.5px] border-dashed border-hairline-2 bg-surface p-4 text-center">
                <div className="font-mono text-2xl tracking-[0.3em] text-ink">{pending.userCode}</div>
              </div>
              {pending.verificationUriComplete && (
                <div className="mt-2 flex items-start gap-1.5">
                  <a
                    href={pending.verificationUriComplete}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="min-w-0 flex-1 break-all font-mono text-[11px] leading-relaxed text-brand underline underline-offset-2"
                  >
                    {pending.verificationUriComplete}
                  </a>
                  <CopyButton
                    text={pending.verificationUriComplete}
                    label={t('common.copyLink')}
                    className={COPY_BTN_BESIDE_TEXT}
                  />
                </div>
              )}
              <div className="mt-3 flex items-center justify-center gap-1.5 text-[11.5px] text-ink-3">
                <RefreshCw className="size-3 animate-spin" aria-hidden="true" />
                {t('credentials.kiroDevicePolling')}
              </div>
            </Section>
          )}
        </div>

        <DialogFooter>
          <Button type="button" variant="outline" onClick={() => handleOpenChange(false)} disabled={busy}>
            {t('common.cancel')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
