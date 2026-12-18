// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useState } from 'react'
import { Eye, EyeOff, RefreshCw } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { storage } from '@/lib/storage'
import { isRateLimitedError, isUnauthorizedError, retryAfterSeconds } from '@/lib/admin-auth'
import { verifyAdminPassword } from '@/api/credentials'
import { extractErrorMessage } from '@/lib/utils'
import { toast } from '@/lib/toast'
import { Input } from '@/components/ui/input'
import { Button } from '@/components/ui/button'

interface LoginPageProps {
  onLogin: (apiKey: string) => void
}

/** 字段标签：与 `.panel-title` / `Metric` 标签同款小型大写字 */
const LABEL = 'block text-[10.5px] font-semibold uppercase tracking-[.07em] text-ink-3'

export function LoginPage({ onLogin }: LoginPageProps) {
  const { t } = useTranslation()
  const [apiKey, setApiKey] = useState('')
  const [loading, setLoading] = useState(false)
  const [showPassword, setShowPassword] = useState(false)
  // 连续输错锁定后的剩余等待秒数；>0 时禁用登录按钮并持续倒计时
  const [lockRemaining, setLockRemaining] = useState(0)

  useEffect(() => {
    if (lockRemaining <= 0) return
    const timer = window.setInterval(() => {
      setLockRemaining((prev) => Math.max(0, prev - 1))
    }, 1000)
    return () => window.clearInterval(timer)
  }, [lockRemaining > 0])

  const locked = lockRemaining > 0

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault()
    const key = apiKey.trim()
    if (!key || loading || locked) return

    setLoading(true)
    try {
      await verifyAdminPassword(key)
      storage.setApiKey(key)
      onLogin(key)
    } catch (error) {
      if (isRateLimitedError(error)) {
        const seconds = retryAfterSeconds(error) ?? 60
        setLockRemaining(seconds)
        toast.error(t('login.tooManyAttempts', { seconds }))
      } else {
        toast.error(
          isUnauthorizedError(error)
            ? t('login.invalidPassword')
            : extractErrorMessage(error)
        )
      }
    } finally {
      setLoading(false)
    }
  }

  return (
    // 登录页无设计稿，按已建立的令牌与原语推导：`bg` 页面底 + 氛围极光柔光 + `.panel` 卡片 + `.field` + `.btn-primary`
    <div className="relative grid min-h-screen place-items-center overflow-hidden bg-app-canvas p-4">
      <div
        aria-hidden="true"
        className="pointer-events-none absolute left-1/2 top-1/2 h-[420px] w-[560px] -translate-x-1/2 -translate-y-1/2 rounded-full opacity-25 blur-3xl"
        style={{ background: 'radial-gradient(circle, hsl(var(--primary) / 0.36) 0%, transparent 70%)' }}
      />
      <div className="relative w-full max-w-[368px] rounded-[16px] border border-transparent bg-chat-canvas p-7 shadow-pop">
        {/* 品牌区：徽标与文案沿用侧栏同款 Aurora 徽标与字号比例，放大一档（30→42px） */}
        <div className="flex items-center gap-3.5">
          {/* 须走 BASE_URL 拼接（vite base 只重写 index.html 的 src，不重写 TS 字符串），详见 sidebar.tsx 注释 */}
          <img
            src={`${import.meta.env.BASE_URL}logo-aurora-dark.svg`}
            alt="Kiro2CCProxy"
            className="hidden size-[42px] shrink-0 rounded-[10px] shadow-hair dark:block"
          />
          <img
            src={`${import.meta.env.BASE_URL}logo-aurora-light.svg`}
            alt="Kiro2CCProxy"
            className="size-[42px] shrink-0 rounded-[10px] shadow-hair dark:hidden"
          />
          <div className="min-w-0">
            <div className="text-[18px] font-semibold leading-[1.2] tracking-[-.025em] text-ink">Kiro2CCProxy</div>
            <div className="mt-0.5 text-[11.5px] tracking-[.02em] text-ink-3">{t('dashboard.consoleSubtitle')}</div>
          </div>
        </div>

        <p className="mt-5 text-[12px] leading-[1.6] text-ink-2">{t('login.description')}</p>

        <form onSubmit={handleSubmit} className="mt-4 flex flex-col gap-2">
          <label htmlFor="admin-psw" className={LABEL}>
            {t('settings.adminPassword')}
          </label>
          <div className="relative">
            <Input
              id="admin-psw"
              type={showPassword ? 'text' : 'password'}
              autoComplete="current-password"
              value={apiKey}
              onChange={(e) => setApiKey(e.target.value)}
              disabled={loading}
              className="h-9 rounded-[8px] pr-9 text-[12.5px]"
            />
            <button
              type="button"
              aria-label={showPassword ? t('login.hidePassword') : t('login.showPassword')}
              aria-pressed={showPassword}
              title={showPassword ? t('login.hidePassword') : t('login.showPassword')}
              onClick={() => setShowPassword((v) => !v)}
              disabled={loading}
              className="absolute right-1 top-1/2 grid size-7 -translate-y-1/2 place-items-center rounded-[6px] text-ink-3 transition-colors hover:bg-surface-3 hover:text-ink focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-brand disabled:cursor-not-allowed disabled:opacity-50"
            >
              {showPassword ? (
                <EyeOff className="size-[15px]" strokeWidth={1.7} aria-hidden="true" />
              ) : (
                <Eye className="size-[15px]" strokeWidth={1.7} aria-hidden="true" />
              )}
            </button>
          </div>
          <Button
            type="submit"
            className="mt-2.5 h-9 w-full rounded-[8px]"
            disabled={!apiKey.trim() || loading || locked}
          >
            {loading ? <RefreshCw className="animate-spin" aria-hidden="true" /> : null}
            {loading
              ? t('login.verifying')
              : locked
                ? t('login.lockedButton', { seconds: lockRemaining })
                : t('login.loginButton')}
          </Button>
          {locked && (
            <p role="status" className="text-center text-[11.5px] leading-relaxed text-danger">
              {t('login.lockedHint', { seconds: lockRemaining })}
            </p>
          )}
        </form>
      </div>
    </div>
  )
}
