// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  deleteCodexAccount,
  finishCodexLogin,
  getCodexAccountModels,
  getCodexAccountSupportedModels,
  getCodexAccounts,
  getCodexEnabled,
  getCodexResetCredits,
  importCodexAccounts,
  refreshCodexAccount,
  refreshCodexUsage,
  resetCodexAccount,
  resetCodexCredits,
  setCodexAccountDisabled,
  setCodexEnabled,
  startCodexLogin,
  testCodexAccount,
} from '@/api/codex'
import type { CodexImportKind } from '@/types/codex'

const ACCOUNTS_KEY = ['codexAccounts']

export function useCodexAccountModels(enabled: boolean) {
  return useQuery({
    queryKey: ['codexAccountModels'],
    queryFn: () => getCodexAccountModels(),
    enabled,
    staleTime: 0,
    retry: false,
  })
}

/** 查询单个 Codex 账号支持且可路由的模型（测试连接弹窗用；失败不重试） */
export function useCodexAccountSupportedModels(id: number | null) {
  return useQuery({
    queryKey: ['codexAccountModels', id],
    queryFn: () => getCodexAccountSupportedModels(id!),
    enabled: id !== null,
    staleTime: 60_000,
    retry: false,
  })
}

export function useCodexEnabled() {
  return useQuery({ queryKey: ['codexEnabled'], queryFn: getCodexEnabled })
}

export function useSetCodexEnabled() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setCodexEnabled,
    // 持久化失败时运行时可能已变化，失败路径也要刷新以与后端对齐；
    // 同时失效账号列表缓存，使侧边栏账号总数随开关立即更新
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ['codexEnabled'] })
      queryClient.invalidateQueries({ queryKey: ACCOUNTS_KEY })
    },
  })
}

/** 开关开启时才拉取账号列表；30s 轮询让用量与状态保持新鲜 */
export function useCodexAccounts(enabled: boolean) {
  return useQuery({
    queryKey: ACCOUNTS_KEY,
    queryFn: getCodexAccounts,
    enabled,
    refetchInterval: 30_000,
  })
}

function useAccountMutation<TArg, TResult>(fn: (arg: TArg) => Promise<TResult>) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: fn,
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ACCOUNTS_KEY })
    },
  })
}

export const useDeleteCodexAccount = () => useAccountMutation(deleteCodexAccount)
export const useResetCodexAccount = () => useAccountMutation(resetCodexAccount)
export const useRefreshCodexAccount = () => useAccountMutation(refreshCodexAccount)
export const useRefreshCodexUsage = () => useAccountMutation(refreshCodexUsage)
export const useTestCodexAccount = () =>
  useAccountMutation(({ id, model, signal }: { id: number; model?: string; signal?: AbortSignal }) =>
    testCodexAccount(id, model, signal),
  )
export const useSetCodexDisabled = () =>
  useAccountMutation(({ id, disabled }: { id: number; disabled: boolean }) => setCodexAccountDisabled(id, disabled))
export const useImportCodexAccounts = () =>
  useAccountMutation(({ kind, tokens }: { kind: CodexImportKind; tokens: string[] }) =>
    importCodexAccounts(kind, tokens),
  )
export const useStartCodexLogin = () => useMutation({ mutationFn: startCodexLogin })
export const useFinishCodexLogin = () =>
  useAccountMutation(({ sessionId, callbackUrl }: { sessionId: string; callbackUrl: string }) =>
    finishCodexLogin(sessionId, callbackUrl),
  )

export function useCodexResetCredits(id: number) {
  return useQuery({
    queryKey: ['codexResetCredits', id],
    queryFn: () => getCodexResetCredits(id),
    retry: false,
  })
}

export function useResetCodexCredits() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: number) => resetCodexCredits(id),
    onSettled: (_data, _error, id) => {
      queryClient.invalidateQueries({ queryKey: ACCOUNTS_KEY })
      queryClient.invalidateQueries({ queryKey: ['codexResetCredits', id] })
      queryClient.invalidateQueries({ queryKey: ['codexStats'] })
    },
  })
}
