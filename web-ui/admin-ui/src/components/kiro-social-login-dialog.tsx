// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useRef, useState } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { ExternalLink, LogIn, RefreshCw, UserRoundPlus } from 'lucide-react'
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
import { Field, Section } from '@/components/credential-form-kit'
import { startKiroSocialLogin, finishKiroSocialLogin } from '@/api/credentials'
import { toast } from '@/lib/toast'
import { extractErrorMessage } from '@/lib/utils'
import type { StartKiroSocialLoginResponse } from '@/types/api'

interface KiroSocialLoginDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
}

/** Kiro Social（Google / GitHub）登录：打开门户 → 粘贴回调 URL → 完成 */
export function KiroSocialLoginDialog({ open, onOpenChange }: KiroSocialLoginDialogProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [session, setSession] = useState<StartKiroSocialLoginResponse | null>(null)
  const [callbackUrl, setCallbackUrl] = useState('')
  const [busy, setBusy] = useState(false)
  // 同步锁：防止双击并发发起两次 start
  const startLockRef = useRef(false)
  // 代际计数：每次 reset（关闭/重开）自增，请求返回时比对，
  // 丢弃「上一轮打开」遗留的迟到结果
  const epochRef = useRef(0)

  const reset = () => {
    epochRef.current += 1
    setSession(null)
    setCallbackUrl('')
    setBusy(false)
    startLockRef.current = false
  }

  const handleOpenChange = (next: boolean) => {
    if (!next) reset()
    onOpenChange(next)
  }

  /** 生成授权链接并尝试新标签打开（被拦截时链接仍可点击） */
  const handleStart = async () => {
    if (startLockRef.current) return
    startLockRef.current = true
    const epoch = ++epochRef.current
    setBusy(true)
    try {
      const next = await startKiroSocialLogin()
      // 关闭或重新打开过弹窗：丢弃本轮迟到结果
      if (epoch !== epochRef.current) return
      setSession(next)
      window.open(next.authUrl, '_blank', 'noopener,noreferrer')
    } catch (error) {
      if (epoch === epochRef.current) toast.error(extractErrorMessage(error))
    } finally {
      if (epoch === epochRef.current) {
        startLockRef.current = false
        setBusy(false)
      }
    }
  }

  const handleFinish = async () => {
    const url = callbackUrl.trim()
    if (!url) return
    const epoch = epochRef.current
    setBusy(true)
    try {
      const result = await finishKiroSocialLogin({ callbackUrl: url })
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
      // 关闭或重开过弹窗：不再误关新会话或清空用户已粘贴的内容
      if (epoch !== epochRef.current) return
      toast.success(result.message)
      handleOpenChange(false)
    } catch (error) {
      if (epoch === epochRef.current) toast.error(extractErrorMessage(error))
    } finally {
      if (epoch === epochRef.current) setBusy(false)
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
            <DialogTitle>{t('credentials.kiroSocialDialogTitle')}</DialogTitle>
          </div>
          <DialogDescription>
            <Trans
              i18nKey="credentials.kiroSocialHint"
              components={{ strong: <strong className="font-semibold text-ink" /> }}
            />
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          <Section icon={ExternalLink} title={t('credentials.kiroSocialStepOpen')}>
            <Button
              type="button"
              className="w-full"
              onClick={handleStart}
              disabled={busy}
            >
              {busy && !session ? (
                <RefreshCw className="size-3.5 animate-spin" aria-hidden="true" />
              ) : (
                <ExternalLink className="size-3.5" aria-hidden="true" />
              )}
              {t('credentials.kiroSocialOpenPage')}
            </Button>
            {session && (
              <div className="mt-2 flex items-start gap-1.5">
                <a
                  href={session.authUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="min-w-0 flex-1 break-all font-mono text-[11px] leading-relaxed text-brand underline underline-offset-2"
                >
                  {session.authUrl}
                </a>
                <CopyButton text={session.authUrl} label={t('common.copyLink')} className={COPY_BTN_BESIDE_TEXT} />
              </div>
            )}
          </Section>

          {session && (
            <Section icon={LogIn} title={t('credentials.kiroSocialStepCallback')}>
              <Field label={t('credentials.kiroSocialCallbackLabel')} htmlFor="kiro-callback">
                <Input
                  id="kiro-callback"
                  placeholder="http://127.0.0.1:3128/oauth/callback?code=...&state=..."
                  value={callbackUrl}
                  onChange={(e) => setCallbackUrl(e.target.value)}
                  disabled={busy}
                />
              </Field>
            </Section>
          )}
        </div>

        <DialogFooter>
          <Button type="button" variant="outline" onClick={() => handleOpenChange(false)} disabled={busy}>
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            onClick={handleFinish}
            disabled={busy || !session || !callbackUrl.trim()}
          >
            {busy && session && <RefreshCw className="size-3.5 animate-spin" aria-hidden="true" />}
            {t('credentials.kiroSocialFinish')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
