// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useTranslation } from 'react-i18next'
import { ModalityIcons } from '@/components/modality-icons'
import { CardHeader } from '@/components/ui/card-header'
import { useCredentialModels } from '@/hooks/use-credentials'
import { parseError } from '@/lib/utils'
import { AUTO_MODEL_ID, familyLabel, formatRate, formatRateRange, groupByFamily, rateRange } from '@/lib/model-family'

interface CredentialModelsCardProps {
  credentialId: number | null
  enabled: boolean
}

/** 账号详情弹窗底部的「支持的模型」卡片：实时查询上游，失败展示错误，不阻塞上方内容 */
export function CredentialModelsCard({ credentialId, enabled }: CredentialModelsCardProps) {
  const { t } = useTranslation()
  const { data, isLoading, error } = useCredentialModels(enabled ? credentialId : null)
  const groups = data ? groupByFamily(data.data) : []
  // 模型总数展示在卡片标题后；auto 是本代理的智能路由伪模型，非上游真实模型，不计入
  // 加载中或失败时 data 为空，不显示数字
  const total = data?.data.filter((m) => m.id !== AUTO_MODEL_ID).length
  const title = t('credentials.modelsSectionTitle')

  return (
    <div className="space-y-2.5 rounded-lg border border-transparent bg-surface-2 p-3 px-3.5">
      <CardHeader
        label={
          <span className="flex items-center gap-2">
            {title}
            {/* 数量用带单位的徽章而非裸数字，与账号行模型数徽标同款 */}
            {total != null && (
              <span
                title={t('credentials.modelCountTooltip')}
                className="flex-none whitespace-nowrap rounded-[4px] bg-surface-3/80 px-1.5 py-0.5 font-mono text-[10.5px] font-semibold tracking-[0.02em] text-ink-2"
              >
                {t('credentials.modelCountBadge', { count: total })}
              </span>
            )}
          </span>
        }
        icon={
          <svg className="h-3 w-3" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
            <path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20" />
            <path d="M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z" />
          </svg>
        }
      />

      {isLoading && (
        <div className="flex items-center justify-center py-3">
          <div className="h-5 w-5 animate-spin rounded-full border-2 border-brand border-t-transparent" />
        </div>
      )}

      {error && (() => {
        const parsed = parseError(error)
        return (
          <div className="space-y-1 rounded-md border border-transparent bg-danger-soft p-2.5 text-center">
            <div className="text-[11.5px] font-medium text-danger">{parsed.title}</div>
            {parsed.detail && <p className="text-[10.5px] leading-relaxed text-ink-3">{parsed.detail}</p>}
          </div>
        )
      })()}

      {data && groups.length === 0 && (
        <div className="py-2 text-center text-[11.5px] text-ink-3">
          {t('credentials.modelsSectionEmpty')}
        </div>
      )}

      {groups.map((group) => (
        <div key={group.name} className="space-y-1 rounded-md border border-transparent bg-surface p-2 px-2.5">
          <div className="flex items-center justify-between gap-2">
            <span className="truncate text-[11.5px] font-semibold text-ink-2">{familyLabel(group.name, t)}</span>
            <span className="shrink-0 text-[10.5px] text-ink-3">{formatRateRange(rateRange(group.models))}</span>
          </div>
          <ul className="space-y-1">
            {group.models.map((model) => (
              <li key={model.id} className="flex items-center justify-between gap-2 text-[11.5px]">
                <span className="truncate font-mono text-ink-2" title={model.display_name || model.id}>
                  {model.id}
                </span>
                <span className="flex shrink-0 items-center gap-1.5">
                  <ModalityIcons inputTypes={model.input_types} />
                  <span className="font-mono tabular-nums text-ink-3">
                    {model.rate_multiplier != null ? formatRate(model.rate_multiplier) : '—'}
                  </span>
                </span>
              </li>
            ))}
          </ul>
        </div>
      ))}
    </div>
  )
}