// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState, useEffect, useCallback } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import i18n from '@/i18n'
import { storage } from '@/lib/storage'
import { checkStoredAdminSession } from '@/lib/admin-auth'
import {
  registerRateLimitedHandler,
  registerUnauthorizedHandler,
  resetUnauthorizedNotice,
  verifyAdminPassword,
} from '@/api/credentials'
import { toast } from '@/lib/toast'
import { LoginPage } from '@/components/login-page'
import { Dashboard } from '@/components/dashboard'
import { Toaster } from '@/components/ui/sonner'
import { ConfirmDialogHost } from '@/components/ui/confirm-dialog'

function App() {
  const queryClient = useQueryClient()
  const [isLoggedIn, setIsLoggedIn] = useState(false)
  const [checking, setChecking] = useState(() => Boolean(storage.getApiKey()))
  // 管理密码连续输错锁定后的初始剩余秒数（由启动校验或已登录会话的 429 透传给登录页）
  const [loginLockSeconds, setLoginLockSeconds] = useState<number | null>(null)

  const handleSessionExpired = useCallback(() => {
    queryClient.clear()
    setIsLoggedIn(false)
    toast.error(i18n.t('login.sessionExpired'))
  }, [queryClient])

  const handleRateLimited = useCallback((seconds: number | null) => {
    queryClient.clear()
    setIsLoggedIn(false)
    setLoginLockSeconds(seconds)
  }, [queryClient])

  useEffect(() => {
    registerUnauthorizedHandler(handleSessionExpired)
    return () => registerUnauthorizedHandler(null)
  }, [handleSessionExpired])

  useEffect(() => {
    registerRateLimitedHandler(handleRateLimited)
    return () => registerRateLimitedHandler(null)
  }, [handleRateLimited])

  useEffect(() => {
    let cancelled = false
    if (!storage.getApiKey()) {
      setChecking(false)
      return
    }
    const controller = new AbortController()
    checkStoredAdminSession(storage, (apiKey) =>
      verifyAdminPassword(apiKey, controller.signal)
    ).then((result) => {
      if (cancelled) return
      if (result.status === 'authenticated') {
        resetUnauthorizedNotice()
        setIsLoggedIn(true)
      } else if (result.status === 'invalid') {
        handleSessionExpired()
      } else if (result.status === 'locked') {
        setLoginLockSeconds(result.seconds)
      }
      setChecking(false)
    })
    return () => {
      cancelled = true
      controller.abort()
    }
  }, [handleSessionExpired])

  const handleLogin = () => {
    resetUnauthorizedNotice()
    setLoginLockSeconds(null)
    setIsLoggedIn(true)
  }

  const handleLogout = () => {
    queryClient.clear()
    setIsLoggedIn(false)
  }

  return (
    <>
      {checking ? null : isLoggedIn ? (
        <Dashboard onLogout={handleLogout} />
      ) : (
        <LoginPage onLogin={handleLogin} initialLockSeconds={loginLockSeconds} />
      )}
      <ConfirmDialogHost />
      <Toaster position="top-right" duration={2000} />
    </>
  )
}

export default App
