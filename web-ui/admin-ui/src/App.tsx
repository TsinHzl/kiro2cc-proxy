// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useState, useEffect, useCallback } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import i18n from '@/i18n'
import { storage } from '@/lib/storage'
import { checkStoredAdminSession } from '@/lib/admin-auth'
import {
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

  const handleSessionExpired = useCallback(() => {
    queryClient.clear()
    setIsLoggedIn(false)
    toast.error(i18n.t('login.sessionExpired'))
  }, [queryClient])

  useEffect(() => {
    registerUnauthorizedHandler(handleSessionExpired)
    return () => registerUnauthorizedHandler(null)
  }, [handleSessionExpired])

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
      if (result === 'authenticated') {
        resetUnauthorizedNotice()
        setIsLoggedIn(true)
      } else if (result === 'invalid') {
        handleSessionExpired()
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
        <LoginPage onLogin={handleLogin} />
      )}
      <ConfirmDialogHost />
      <Toaster position="top-right" duration={2000} />
    </>
  )
}

export default App
