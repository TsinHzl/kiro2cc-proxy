// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ExternalLink, KeyRound, LogIn, RefreshCw, UserRoundPlus } from 'lucide-react'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Input, FIELD_BOX } from '@/components/ui/input'
import { COPY_BTN_BESIDE_TEXT, CopyButton } from '@/components/copy-button'
import { Field, Section } from '@/components/credential-form-kit'
import { Segmented } from '@/components/toolbar'
import {
  useFinishCodexLogin,
  useImportCodexAccounts,
  useStartCodexLogin,
} from '@/hooks/use-codex'
import { toast } from '@/lib/toast'
import { cn, extractErrorMessage } from '@/lib/utils'
import type { CodexImportKind, CodexLoginSession } from '@/types/codex'

type Mode = 'oauth' | CodexImportKind

interface CodexAddAccountDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
}

/** 添加 Codex 账号：OAuth 授权登录 / 导入 refresh_token / 导入 access_token */
export function CodexAddAccountDialog({ open, onOpenChange }: CodexAddAccountDialogProps) {
  const { t } = useTranslation()
  const [mode, setMode] = useState<Mode>('oauth')
  const [session, setSession] = useState<CodexLoginSession | null>(null)
  const [callbackUrl, setCallbackUrl] = useState('')
  const [tokens, setTokens] = useState('')
  const startLogin = useStartCodexLogin()
  const finishLogin = useFinishCodexLogin()
  const importAccounts = useImportCodexAccounts()
  // 代际计数：关闭 / 重开弹窗后丢弃上一轮迟到的结果
  const epochRef = useRef(0)
  const busy = startLogin.isPending || finishLogin.isPending || importAccounts.isPending

  const reset = () => {
    epochRef.current += 1
    setSession(null)
    setCallbackUrl('')
    setTokens('')
  }

  const handleOpenChange = (next: boolean) => {
    if (!next) reset()
    onOpenChange(next)
  }

  const handleStart = () => {
    const epoch = ++epochRef.current
    startLogin.mutate(undefined, {
      onSuccess: (next) => {
        if (epoch !== epochRef.current) return
        setSession(next)
        window.open(next.authUrl, '_blank', 'noopener,noreferrer')
      },
      onError: (e) => toast.error(extractErrorMessage(e)),
    })
  }

  const handleFinish = () => {
    if (!session) return
    const epoch = epochRef.current
    finishLogin.mutate(
      { sessionId: session.sessionId, callbackUrl: callbackUrl.trim() },
      {
        onSuccess: (res) => {
          toast.success(res.message)
          if (epoch === epochRef.current) handleOpenChange(false)
        },
        onError: (e) => toast.error(extractErrorMessage(e)),
      },
    )
  }

  const handleImport = () => {
    if (mode === 'oauth') return
    const list = tokens
      .split('\n')
      .map((line) => line.trim())
      .filter(Boolean)
    importAccounts.mutate(
      { kind: mode, tokens: list },
      {
        onSuccess: (results) => {
          const ok = results.filter((r) => r.ok).length
          const failed = results.filter((r) => !r.ok)
          if (failed.length === 0) {
            toast.success(t('codex.importDone', { count: ok }))
            handleOpenChange(false)
            return
          }
          toast.warning(t('codex.importPartial', { success: ok, fail: failed.length, error: failed[0].error ?? '' }))
        },
        onError: (e) => toast.error(extractErrorMessage(e)),
      },
    )
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <div className="flex items-center gap-2.5">
            <span className="grid size-[34px] shrink-0 place-items-center rounded-[9px] bg-brand-soft text-brand">
              <UserRoundPlus className="size-4" aria-hidden="true" />
            </span>
            <DialogTitle>{t('codex.addDialogTitle')}</DialogTitle>
          </div>
          <DialogDescription>
            {t('codex.addDialogDesc')}{' '}
            {mode === 'oauth' && (
              <strong className="font-semibold text-ink">{t('codex.oauthCallbackHint')}</strong>
            )}
          </DialogDescription>
        </DialogHeader>

        <Segmented<Mode>
          value={mode}
          onChange={setMode}
          groupLabel={t('codex.addMode')}
          options={[
            { key: 'oauth', label: t('codex.modeOauth') },
            { key: 'refresh_token', label: t('codex.modeRefreshToken') },
            { key: 'access_token', label: t('codex.modeAccessToken') },
          ]}
        />

        {mode === 'oauth' ? (
          <div className="space-y-4">
            <Section icon={ExternalLink} title={t('codex.oauthStepOpen')}>
              <Button type="button" className="w-full" onClick={handleStart} disabled={busy}>
                {startLogin.isPending ? (
                  <RefreshCw className="size-3.5 animate-spin" aria-hidden="true" />
                ) : (
                  <ExternalLink className="size-3.5" aria-hidden="true" />
                )}
                {t('codex.oauthOpenPage')}
              </Button>
              {session && (
                <div className="flex items-start gap-1.5">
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
              <Section icon={LogIn} title={t('codex.oauthStepCallback')}>
                <Field label={t('codex.oauthCallbackLabel')} htmlFor="codex-callback">
                  <Input
                    id="codex-callback"
                    placeholder="http://localhost:1455/auth/callback?code=...&state=..."
                    value={callbackUrl}
                    onChange={(e) => setCallbackUrl(e.target.value)}
                    disabled={busy}
                  />
                </Field>
              </Section>
            )}
          </div>
        ) : (
          <Section icon={KeyRound} title={t(mode === 'refresh_token' ? 'codex.modeRefreshToken' : 'codex.modeAccessToken')}>
            <Field
              label={t('codex.tokensLabel')}
              htmlFor="codex-tokens"
              hint={t(mode === 'refresh_token' ? 'codex.refreshTokenHint' : 'codex.accessTokenHint')}
            >
              <textarea
                id="codex-tokens"
                value={tokens}
                onChange={(e) => setTokens(e.target.value)}
                disabled={busy}
                spellCheck={false}
                placeholder={t('codex.tokensPlaceholder')}
                className={cn(FIELD_BOX, 'h-[160px] w-full resize-none py-2 font-mono leading-[1.6] outline-none focus:border-brand disabled:cursor-not-allowed disabled:opacity-50')}
              />
            </Field>
          </Section>
        )}

        <DialogFooter>
          <Button type="button" variant="outline" onClick={() => handleOpenChange(false)} disabled={busy}>
            {t('common.cancel')}
          </Button>
          {mode === 'oauth' ? (
            <Button type="button" onClick={handleFinish} disabled={busy || !session || !callbackUrl.trim()}>
              {finishLogin.isPending && <RefreshCw className="size-3.5 animate-spin" aria-hidden="true" />}
              {t('codex.oauthFinish')}
            </Button>
          ) : (
            <Button type="button" onClick={handleImport} disabled={busy || !tokens.trim()}>
              {importAccounts.isPending && <RefreshCw className="size-3.5 animate-spin" aria-hidden="true" />}
              {t('codex.import')}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
