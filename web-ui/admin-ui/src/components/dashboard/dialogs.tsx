// Copyright (c) 2026 Harllan He. Licensed under MIT.
// Dashboard 对话框群区块（自 dashboard.tsx 拆出，纯代码搬移）
import { BalanceDialog } from '@/components/balance-dialog'
import { ModelsDialog } from '@/components/models-dialog'
import { BatchImportDialog } from '@/components/batch-import-dialog'
import { ExportAccountsDialog } from '@/components/export-accounts-dialog'
import { KiroLoginChoiceDialog } from '@/components/kiro-login-choice-dialog'
import { KiroSocialLoginDialog } from '@/components/kiro-social-login-dialog'
import { KiroDeviceLoginDialog } from '@/components/kiro-device-login-dialog'
import { BatchVerifyDialog } from '@/components/batch-verify-dialog'
import type { VerifyResult } from '@/components/batch-verify-dialog'
import type { CredentialStatusItem } from '@/types/api'
import type { AccountStateFor } from '@/lib/account-state'

interface DashboardDialogsProps {
  stateFor: AccountStateFor
  selectedCredentialId: number | null
  /** 当前选中账号的状态项；列表未加载完 / 账号已删除时为 null */
  selectedCredential: CredentialStatusItem | null
  balanceDialogOpen: boolean
  setBalanceDialogOpen: (v: boolean) => void
  modelsCredentialId: number | null
  modelsDialogOpen: boolean
  setModelsDialogOpen: (v: boolean) => void
  kiroSocialDialogOpen: boolean
  setKiroSocialDialogOpen: (v: boolean) => void
  kiroDeviceDialogOpen: boolean
  setKiroDeviceDialogOpen: (v: boolean) => void
  kiroLoginChoiceOpen: boolean
  setKiroLoginChoiceOpen: (v: boolean) => void
  batchImportDialogOpen: boolean
  setBatchImportDialogOpen: (v: boolean) => void
  exportDialogOpen: boolean
  setExportDialogOpen: (v: boolean) => void
  credentials: CredentialStatusItem[]
  verifyDialogOpen: boolean
  setVerifyDialogOpen: (v: boolean) => void
  verifying: boolean
  verifyProgress: { current: number; total: number }
  verifyResults: Map<number, VerifyResult>
  handleCancelVerify: () => void
}

export function DashboardDialogs({
  stateFor,
  selectedCredentialId,
  selectedCredential,
  balanceDialogOpen,
  setBalanceDialogOpen,
  modelsCredentialId,
  modelsDialogOpen,
  setModelsDialogOpen,
  kiroSocialDialogOpen,
  setKiroSocialDialogOpen,
  kiroDeviceDialogOpen,
  setKiroDeviceDialogOpen,
  kiroLoginChoiceOpen,
  setKiroLoginChoiceOpen,
  batchImportDialogOpen,
  setBatchImportDialogOpen,
  exportDialogOpen,
  setExportDialogOpen,
  credentials,
  verifyDialogOpen,
  setVerifyDialogOpen,
  verifying,
  verifyProgress,
  verifyResults,
  handleCancelVerify,
}: DashboardDialogsProps) {
  return (
    <>
      {/* 登录方式选择对话框：关闭自身的同时打开对应登录流程 */}
      <KiroLoginChoiceDialog
        open={kiroLoginChoiceOpen}
        onOpenChange={setKiroLoginChoiceOpen}
        onChooseSocial={() => {
          setKiroLoginChoiceOpen(false)
          setKiroSocialDialogOpen(true)
        }}
        onChooseDevice={() => {
          setKiroLoginChoiceOpen(false)
          setKiroDeviceDialogOpen(true)
        }}
      />

      {/* Kiro OAuth 登录对话框 */}
      <KiroSocialLoginDialog open={kiroSocialDialogOpen} onOpenChange={setKiroSocialDialogOpen} />
      <KiroDeviceLoginDialog open={kiroDeviceDialogOpen} onOpenChange={setKiroDeviceDialogOpen} />

      {/* 余额对话框 */}
      <BalanceDialog
        state={selectedCredential ? stateFor(selectedCredential) : null}
        credentialId={selectedCredentialId}
        credential={selectedCredential}
        open={balanceDialogOpen}
        onOpenChange={setBalanceDialogOpen}
      />

      {/* 支持模型对话框 */}
      <ModelsDialog
        credentialId={modelsCredentialId}
        open={modelsDialogOpen}
        onOpenChange={setModelsDialogOpen}
      />

      {/* 添加凭据对话框 */}

      {/* 批量导入对话框 */}
      <BatchImportDialog
        open={batchImportDialogOpen}
        onOpenChange={setBatchImportDialogOpen}
      />

      {/* 导出账号对话框 */}
      <ExportAccountsDialog
        open={exportDialogOpen}
        onOpenChange={setExportDialogOpen}
        credentials={credentials}
      />

      {/* 批量验活对话框 */}
      <BatchVerifyDialog
        open={verifyDialogOpen}
        onOpenChange={setVerifyDialogOpen}
        verifying={verifying}
        progress={verifyProgress}
        results={verifyResults}
        onCancel={handleCancelVerify}
      />
    </>
  )
}
