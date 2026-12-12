// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 「使用密钥」弹窗：按客户端生成可直接粘贴的接入配置（Claude Code / Codex CLI / OpenCode）
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { AlertCircle, Info, KeySquare } from 'lucide-react'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Segmented, type SegmentedOption } from '@/components/toolbar'
import { CodeBlock } from '@/components/docs/EndpointDoc'
import { OutcomeBanner } from '@/components/api-keys/key-form-shared'
import { useModels } from '@/hooks/use-credentials'
import {
  buildClaudeCodeSettings,
  buildClaudeCodeShell,
  buildCodexConfig,
  buildCodexShell,
  buildOpencodeConfig,
} from '@/lib/client-config'
import type { ApiKeyItem } from '@/types/api'

type ClientTab = 'claude-code' | 'codex-cli' | 'opencode'
type ClaudePlatform = 'unix' | 'windows-cmd' | 'powershell'
type CodexPlatform = 'unix' | 'windows'

export function ClientSetupDialog({ apiKey, onClose }: { apiKey: ApiKeyItem | null; onClose: () => void }) {
  const { t } = useTranslation()
  const [client, setClient] = useState<ClientTab>('claude-code')
  const [claudePlatform, setClaudePlatform] = useState<ClaudePlatform>('unix')
  const [codexPlatform, setCodexPlatform] = useState<CodexPlatform>('unix')
  const open = apiKey !== null
  // 模型清单只在 OpenCode 标签可见时查询，避免每次开弹窗都打一次上游
  const { data: modelsData } = useModels(open && client === 'opencode')

  // 切换 Key 或重新打开时回到默认标签，避免沿用上次停留的位置
  useEffect(() => {
    setClient('claude-code')
    setClaudePlatform('unix')
    setCodexPlatform('unix')
  }, [apiKey?.id, open])

  const baseUrl = window.location.origin
  const key = apiKey?.key ?? ''

  const clientOptions: SegmentedOption<ClientTab>[] = [
    { key: 'claude-code', label: 'Claude Code' },
    { key: 'codex-cli', label: 'Codex CLI' },
    { key: 'opencode', label: 'OpenCode' },
  ]
  const claudePlatformOptions: SegmentedOption<ClaudePlatform>[] = [
    { key: 'unix', label: t('apiKeys.platformUnix') },
    { key: 'windows-cmd', label: t('apiKeys.platformWindowsCmd') },
    { key: 'powershell', label: t('apiKeys.platformPowerShell') },
  ]
  const codexPlatformOptions: SegmentedOption<CodexPlatform>[] = [
    { key: 'unix', label: t('apiKeys.platformUnix') },
    { key: 'windows', label: t('apiKeys.platformWindows') },
  ]

  return (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="flex max-h-[88vh] flex-col gap-0 overflow-hidden rounded-[14px] p-0 sm:max-w-[640px] sm:p-0">
        <DialogHeader className="shrink-0 border-b-[0.5px] border-hairline px-5 pt-4 pb-3 text-left sm:px-6 sm:pb-3.5">
          <div className="flex items-center gap-2.5 pr-6">
            <span className="grid size-[34px] shrink-0 place-items-center rounded-[9px] bg-brand-soft text-brand">
              <KeySquare className="size-4" aria-hidden="true" />
            </span>
            <DialogTitle className="text-[17px] font-semibold tracking-tight text-ink">
              {t('apiKeys.clientSetupTitle')}
            </DialogTitle>
          </div>
          <DialogDescription>{t('apiKeys.clientSetupDesc', { name: apiKey?.name ?? '' })}</DialogDescription>
        </DialogHeader>

        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-5 py-3.5 [scrollbar-width:none] sm:px-6 [&::-webkit-scrollbar]:hidden">
          <Segmented
            value={client}
            onChange={setClient}
            groupLabel={t('apiKeys.clientSetupClientsLabel')}
            options={clientOptions}
          />

          {client === 'claude-code' && (
            <>
              <Segmented
                value={claudePlatform}
                onChange={setClaudePlatform}
                groupLabel={t('apiKeys.platformLabel')}
                options={claudePlatformOptions}
              />
              <CodeBlock
                label={
                  claudePlatform === 'unix'
                    ? t('apiKeys.clientSetupTerminalLabel')
                    : claudePlatform === 'windows-cmd'
                      ? t('apiKeys.clientSetupCommandPromptLabel')
                      : t('apiKeys.platformPowerShell')
                }
                content={buildClaudeCodeShell(baseUrl, key, claudePlatform)}
              />
              <OutcomeBanner tone="warn" icon={AlertCircle}>
                {t('apiKeys.clientSetupSecretWarn')}
              </OutcomeBanner>
              <CodeBlock
                label={claudePlatform === 'unix' ? '~/.claude/settings.json' : '%USERPROFILE%\\.claude\\settings.json'}
                content={buildClaudeCodeSettings(baseUrl, key)}
              />
              <OutcomeBanner tone="brand" icon={Info}>
                {t('apiKeys.clientSetupSessionHint')}
              </OutcomeBanner>
            </>
          )}

          {client === 'codex-cli' && (
            <>
              <Segmented
                value={codexPlatform}
                onChange={setCodexPlatform}
                groupLabel={t('apiKeys.platformLabel')}
                options={codexPlatformOptions}
              />
              <CodeBlock
                label={codexPlatform === 'unix' ? t('apiKeys.clientSetupTerminalLabel') : t('apiKeys.platformPowerShell')}
                content={buildCodexShell(key, codexPlatform)}
              />
              <OutcomeBanner tone="warn" icon={AlertCircle}>
                {t('apiKeys.clientSetupCodexHint')}
              </OutcomeBanner>
              <CodeBlock
                label={codexPlatform === 'unix' ? '~/.codex/config.toml' : '%USERPROFILE%\\.codex\\config.toml'}
                content={buildCodexConfig(baseUrl)}
              />
            </>
          )}

          {client === 'opencode' && (
            <>
              <OutcomeBanner tone="warn" icon={AlertCircle}>
                {t('apiKeys.clientSetupOpencodeHint')}
              </OutcomeBanner>
              <CodeBlock
                label="~/.config/opencode/opencode.json"
                content={buildOpencodeConfig(baseUrl, key, modelsData?.data ?? [])}
              />
            </>
          )}
        </div>

        <DialogFooter className="shrink-0 border-t-[0.5px] border-hairline px-5 py-3 sm:px-6">
          <Button variant="outline" onClick={onClose}>
            {t('common.close')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
