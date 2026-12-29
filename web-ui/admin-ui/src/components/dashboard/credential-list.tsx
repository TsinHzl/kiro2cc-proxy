// Copyright (c) 2026 Harllan He. Licensed under MIT.
// Dashboard 凭据列表区块（自 dashboard.tsx 拆出，纯代码搬移）
import { useTranslation } from 'react-i18next'
import { Download, UserRoundPlus } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { CredentialActionBar } from '@/components/dashboard/credential-action-bar'
import { AccountToolbar, type AccountStatusFilter } from '@/components/account-toolbar'
import { AccountTable } from '@/components/account-table'
import { AccountPanelFoot } from '@/components/account-panel-foot'
import { AccountRow } from '@/components/account-row'
import { accountStatusTargets, type AccountSortKey, type AccountStateFor, type SortDirection } from '@/lib/account-state'
import type { CredentialStatusItem, BalanceResponse } from '@/types/api'

interface CredentialListProps {
  stateFor: AccountStateFor
  allCredentials: CredentialStatusItem[]
  // 操作条
  handleQueryCurrentPageInfo: () => void
  queryingInfo: boolean
  queryInfoProgress: { current: number; total: number }
  openBatchImport: () => void
  openExportDialog: () => void
  handleBatchExport: () => void
  verifying: boolean
  verifyDialogOpen: boolean
  openVerifyDialog: () => void
  verifyProgress: { current: number; total: number }
  openKiroLoginChoice: () => void
  // 工具栏
  searchQuery: string
  onSearchChange: (v: string) => void
  statusFilter: AccountStatusFilter
  onStatusFilterChange: (v: AccountStatusFilter) => void
  counts: Record<AccountStatusFilter, number>
  dataUpdatedAt: number
  // 表格
  paged: CredentialStatusItem[]
  sorted: CredentialStatusItem[]
  allPagedSelected: boolean
  somePagedSelected: boolean
  toggleSelectPage: () => void
  sortKey: AccountSortKey | null
  sortDir: SortDirection
  handleSort: (key: AccountSortKey) => void
  isFiltered: boolean
  clearFilters: () => void
  selectedIds: Set<number>
  batchBusy: boolean
  handleBatchDisabled: (ids: number[], disabled: boolean) => void
  handleBatchVerify: () => void
  handleBatchResetFailure: () => void
  handleBatchDelete: () => void
  deselectAll: () => void
  page: number
  totalPages: number
  itemsPerPage: number
  setCurrentPage: (v: number) => void
  balanceMap: Map<number, BalanceResponse>
  loadingBalanceIds: Set<number>
  rpmByCredential: Record<string, number> | undefined
  toggleSelect: (id: number) => void
  setFailureLogCredentialId: (id: number) => void
  setThrottleLogCredentialId: (id: number) => void
  onViewModels: (id: number) => void
  onTestConnection: (id: number) => void
  onViewUsage: (id: number) => void
  handleViewBalance: (id: number) => void
  setDetailCredentialId: (id: number) => void
  handleRefetchBalance: (id: number) => void
}

export function CredentialList({
  stateFor,
  allCredentials,
  handleQueryCurrentPageInfo,
  queryingInfo,
  queryInfoProgress,
  openBatchImport,
  openExportDialog,
  handleBatchExport,
  verifying,
  verifyDialogOpen,
  openVerifyDialog,
  verifyProgress,
  openKiroLoginChoice,
  searchQuery,
  onSearchChange,
  statusFilter,
  onStatusFilterChange,
  counts,
  dataUpdatedAt,
  paged,
  sorted,
  allPagedSelected,
  somePagedSelected,
  toggleSelectPage,
  sortKey,
  sortDir,
  handleSort,
  isFiltered,
  clearFilters,
  selectedIds,
  batchBusy,
  handleBatchDisabled,
  handleBatchVerify,
  handleBatchResetFailure,
  handleBatchDelete,
  deselectAll,
  page,
  totalPages,
  itemsPerPage,
  setCurrentPage,
  balanceMap,
  loadingBalanceIds,
  rpmByCredential,
  toggleSelect,
  setFailureLogCredentialId,
  setThrottleLogCredentialId,
  onViewModels,
  onTestConnection,
  onViewUsage,
  handleViewBalance,
  setDetailCredentialId,
  handleRefetchBalance,
}: CredentialListProps) {
  const { t } = useTranslation()
  const { enable, disable } = accountStatusTargets(allCredentials, selectedIds)

  return (
        <div className="flex min-h-0 flex-1 flex-col space-y-4">
          {/* 操作条（设计稿 .actionbar） */}
          <CredentialActionBar
            allCredentials={allCredentials}
            handleQueryCurrentPageInfo={handleQueryCurrentPageInfo}
            queryingInfo={queryingInfo}
            queryInfoProgress={queryInfoProgress}
            openBatchImport={openBatchImport}
            openExportDialog={openExportDialog}
            verifying={verifying}
            verifyDialogOpen={verifyDialogOpen}
            openVerifyDialog={openVerifyDialog}
            verifyProgress={verifyProgress}
            openKiroLoginChoice={openKiroLoginChoice}
          />

          {/* 工具栏（设计稿 .toolbar）：搜索 + 状态分段筛选 + 更新时间 */}
          <AccountToolbar
            searchQuery={searchQuery}
            onSearchChange={onSearchChange}
            statusFilter={statusFilter}
            onStatusFilterChange={onStatusFilterChange}
            counts={counts}
            dataUpdatedAt={dataUpdatedAt}
          />

          {allCredentials.length === 0 ? (
            <Card>
              <CardContent className="flex flex-col items-center px-4 py-8 text-center sm:py-10">
                <div className="relative" aria-hidden="true">
                  <img src={`${import.meta.env.BASE_URL}logo-aurora-dark.svg`} alt="" className="hidden size-16 dark:block" />
                  <img src={`${import.meta.env.BASE_URL}logo-aurora-light.svg`} alt="" className="size-16 dark:hidden" />
                  <span className="absolute right-0 top-0 size-3 rounded-full bg-ok ring-2 ring-surface" />
                </div>
                <h2 className="mt-4 text-[17px] font-semibold leading-[1.2] tracking-[-.025em] text-ink">
                  {t('dashboard.noAccounts')}
                </h2>
                <p className="mt-2 text-[12.5px] text-ink-2">{t('dashboard.noAccountsHint')}</p>
                <div className="mt-5 flex flex-wrap justify-center gap-2">
                  <Button type="button" onClick={openKiroLoginChoice}>
                    <UserRoundPlus aria-hidden="true" />
                    {t('dashboard.kiroLoginMenu')}
                  </Button>
                  <Button type="button" variant="outline" onClick={openBatchImport}>
                    <Download aria-hidden="true" />
                    {t('dashboard.batchImport')}
                  </Button>
                </div>
              </CardContent>
            </Card>
          ) : (
            <AccountTable
              rowCount={paged.length}
              allSelected={allPagedSelected}
              someSelected={somePagedSelected}
              onToggleSelectAll={toggleSelectPage}
              sortKey={sortKey}
              sortDir={sortDir}
              onSort={handleSort}
              isFiltered={isFiltered}
              onClearFilters={clearFilters}
              footer={
                <AccountPanelFoot
                  selectedCount={enable.length + disable.length}
                  busy={batchBusy}
                  onBatchEnable={enable.length ? () => handleBatchDisabled(enable, false) : undefined}
                  onBatchDisable={disable.length ? () => handleBatchDisabled(disable, true) : undefined}
                  onBatchVerify={handleBatchVerify}
                  onBatchExport={handleBatchExport}
                  onBatchRestore={handleBatchResetFailure}
                  onBatchDelete={handleBatchDelete}
                  onDeselectAll={deselectAll}
                  totalCount={sorted.length}
                  isFiltered={isFiltered}
                  page={page}
                  totalPages={totalPages}
                  itemsPerPage={itemsPerPage}
                  onPageChange={setCurrentPage}
                />
              }
            >
              {paged.map((credential, index) => (
                <AccountRow
                  state={stateFor(credential)}
                  key={credential.id}
                  credential={credential}
                  sequence={(page - 1) * itemsPerPage + index + 1}
                  balance={balanceMap.get(credential.id) ?? null}
                  loadingBalance={loadingBalanceIds.has(credential.id)}
                  rpm={rpmByCredential?.[String(credential.id)] ?? 0}
                  selected={selectedIds.has(credential.id)}
                  onToggleSelect={() => toggleSelect(credential.id)}
                  onViewFailureLog={(id) => setFailureLogCredentialId(id)}
                  onViewThrottleLog={(id) => setThrottleLogCredentialId(id)}
                  onViewModels={onViewModels}
                  onTestConnection={onTestConnection}
                  onViewUsage={onViewUsage}
                  onViewBalance={handleViewBalance}
                  onViewDetail={(id) => setDetailCredentialId(id)}
                  onRefetchBalance={handleRefetchBalance}
                />
              ))}
            </AccountTable>
          )}
        </div>
  )
}
