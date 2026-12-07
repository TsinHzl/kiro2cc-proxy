// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useTranslation } from 'react-i18next'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { ModalityIcons } from '@/components/modality-icons'
import { useCredentialModels } from '@/hooks/use-credentials'
import { parseError } from '@/lib/utils'
import {
  AUTO_MODEL_ID,
  familyLabel,
  formatRate,
  formatRateRange,
  groupByFamily,
  rateRange,
} from '@/lib/model-family'

interface ModelsDialogProps {
  credentialId: number | null
  open: boolean
  onOpenChange: (open: boolean) => void
}

export function ModelsDialog({ credentialId, open, onOpenChange }: ModelsDialogProps) {
  const { t } = useTranslation()
  const { data, isLoading, error } = useCredentialModels(credentialId)

  const groups = data ? groupByFamily(data.data) : []
  // 模型总数跟随标题展示；auto 是本代理的智能路由伪模型，非上游真实模型，不计入
  // 加载中或失败时 data 为空，不显示数字（与余额弹窗「支持模型」卡片同口径）
  const total = data?.data.filter((m) => m.id !== AUTO_MODEL_ID).length
  const title = t('credentials.modelsDialogTitle', { id: credentialId })

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg sm:pr-4">
        <DialogHeader>
          {/* 数量用带单位的徽章而非裸数字（裸数字易被读成版本号/页码）；
              pr-7 给右上角绝对定位的关闭按钮留出宽度 */}
          <DialogTitle className="flex flex-wrap items-center gap-x-2.5 gap-y-1.5 pr-7">
            {title}
            {total != null && (
              <span
                title={t('credentials.modelCountTooltip')}
                className="flex-none whitespace-nowrap rounded-[4px] bg-surface-3/80 px-1.5 py-0.5 font-mono text-[10.5px] font-semibold tracking-[0.02em] text-ink-2"
              >
                {t('credentials.modelCountBadge', { count: total })}
              </span>
            )}
          </DialogTitle>
        </DialogHeader>

        {isLoading && (
          <div className="flex items-center justify-center py-8">
            <div className="h-8 w-8 animate-spin rounded-full border-b-2 border-brand"></div>
          </div>
        )}

        {error && (() => {
          const parsed = parseError(error)
          return (
            <div className="py-6 space-y-3">
              <div className="flex items-center justify-center gap-2 text-danger">
                <svg className="h-5 w-5" viewBox="0 0 20 20" fill="currentColor">
                  <path fillRule="evenodd" d="M10 18a8 8 0 100-16 8 8 0 000 16zM8.707 7.293a1 1 0 00-1.414 1.414L8.586 10l-1.293 1.293a1 1 0 101.414 1.414L10 11.414l1.293 1.293a1 1 0 001.414-1.414L11.414 10l1.293-1.293a1 1 0 00-1.414-1.414L10 8.586 8.707 7.293z" clipRule="evenodd" />
                </svg>
                <span className="font-medium">{parsed.title}</span>
              </div>
              {parsed.detail && (
                <div className="px-4 text-center text-[11.5px] leading-[1.55] text-ink-3">
                  {parsed.detail}
                </div>
              )}
            </div>
          )
        })()}

        {data && (
          <div className="space-y-3 max-h-[60vh] overflow-y-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
            {groups.map((group) => (
              <div key={group.name} className="border border-transparent border-r-0 rounded-md p-3 pr-0">
                <div className="flex items-center justify-between mb-2">
                  <span className="text-[13px] font-semibold text-ink-1">
                    {familyLabel(group.name, t)}
                  </span>
                  <span className="text-[11.5px] text-ink-3">
                    {formatRateRange(rateRange(group.models))}
                  </span>
                </div>
                <ul className="space-y-1">
                  {group.models.map((model) => {
                    return (
                      <li key={model.id} className="flex items-center justify-between text-[12px]">
                        <span className="font-mono text-ink-2 truncate">{model.id}</span>
                        <span className="ml-2 flex shrink-0 items-center gap-2">
                          <ModalityIcons inputTypes={model.input_types} />
                          <span className="font-mono tabular-nums text-ink-3">
                            {model.rate_multiplier != null ? formatRate(model.rate_multiplier) : '—'}
                          </span>
                        </span>
                      </li>
                    )
                  })}
                </ul>
              </div>
            ))}
          </div>
        )}
      </DialogContent>
    </Dialog>
  )
}
