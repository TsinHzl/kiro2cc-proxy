// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useId } from 'react'
import { useTranslation } from 'react-i18next'
import { FOOT_BTN, PANEL_FOOT, Pager } from '@/components/table-kit'
import { Button } from '@/components/ui/button'

export interface AccountPanelFootProps {
  /** 跨页累计的已选数量；0 时左区整体不渲染 */
  selectedCount: number
  busy: boolean
  onBatchEnable?: () => void
  onBatchDisable?: () => void
  onBatchVerify: () => void
  onBatchExport: () => void
  onBatchRestore: () => void
  onBatchDelete: () => void
  onDeselectAll: () => void
  /** 当前筛选结果总数（分页依据），筛选生效时小于账号总量 */
  totalCount: number
  /** 搜索或状态筛选生效中：计数文案改为「筛选出 N 个」，避免被读成账号总量 */
  isFiltered: boolean
  page: number
  totalPages: number
  itemsPerPage: number
  onPageChange: (page: number) => void
}

/** 面板脚（设计稿 .panel-foot）：左区批量操作（仅有选中时出现），右区计数 + 页码 + 每页条数 */
export function AccountPanelFoot({
  selectedCount,
  busy,
  onBatchEnable,
  onBatchDisable,
  onBatchVerify,
  onBatchExport,
  onBatchRestore,
  onBatchDelete,
  onDeselectAll,
  totalCount,
  isFiltered,
  page,
  totalPages,
  itemsPerPage,
  onPageChange,
}: AccountPanelFootProps) {
  const { t } = useTranslation()
  const hintId = useId()
  const statusButton = (action: 'enable' | 'disable', run?: () => void) => {
    const reason = busy ? t('dashboard.batchBusy') : run ? undefined
      : t(action === 'enable' ? 'dashboard.batchEnableBlocked' : 'dashboard.batchDisableBlocked')
    const id = `${hintId}-${action}`
    return (
      <span className="flex-none" title={reason}>
        <Button
          type="button" variant="ghost"
          className={action === 'disable'
            ? `${FOOT_BTN} text-danger hover:text-danger`
            : `${FOOT_BTN} text-enable hover:text-enable`}
          disabled={busy || !run} aria-describedby={reason ? id : undefined} onClick={run}
        >
          {t(action === 'enable' ? 'dashboard.batchEnable' : 'dashboard.batchDisable')}
        </Button>
        {reason && <span id={id} className="sr-only">{reason}</span>}
      </span>
    )
  }

  return (
    <div className={PANEL_FOOT}>
      {selectedCount > 0 && (
        <>
          <span className="flex-none">{t('dashboard.selectedCount', { count: selectedCount })}</span>
          <button type="button" className={FOOT_BTN} onClick={onBatchVerify}>
            {t('dashboard.batchVerify')}
          </button>
          <button type="button" className={FOOT_BTN} onClick={onBatchExport}>
            {t('dashboard.batchExport')}
          </button>
          {statusButton('enable', onBatchEnable)}
          {statusButton('disable', onBatchDisable)}
          <button type="button" className={FOOT_BTN} disabled={busy} onClick={onBatchRestore}>
            {t('dashboard.batchRestore')}
          </button>
          <button
            type="button"
            className={`${FOOT_BTN} text-danger hover:bg-danger-soft hover:text-danger`}
            disabled={busy}
            onClick={onBatchDelete}
          >
            {t('dashboard.batchDelete')}
          </button>
          <button type="button" className={FOOT_BTN} onClick={onDeselectAll}>
            {t('dashboard.deselectAll')}
          </button>
        </>
      )}

      <div className="ml-auto flex flex-none items-center gap-2">
        <span>{t(isFiltered ? 'credentials.footFiltered' : 'credentials.footTotal', { count: totalCount })}</span>
        {/* 筛选无结果时表体已给出空状态与清除入口，页码与每页条数在此无意义 */}
        {totalCount > 0 && (
          <>
            <Pager page={page} totalPages={totalPages} onPage={onPageChange} />
            <span>{t('credentials.footPerPage', { size: itemsPerPage })}</span>
          </>
        )}
      </div>
    </div>
  )
}
