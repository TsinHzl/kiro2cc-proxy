// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useTranslation } from 'react-i18next'
import { CheckCircle2, ChevronDown, CircleHelp, Copy, FileJson, FileKey } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { copyToClipboard } from '@/lib/clipboard'
import { toast } from '@/lib/toast'
import type { KiroFiles } from '@/lib/kiro-import'

export function KiroFileSummary({ files }: { files: KiroFiles }) {
  const { t } = useTranslation()
  const { token, client } = files
  const rows = [
    { icon: FileKey, label: t('credentials.loginFile'), name: 'kiro-auth-token.json', selected: !!token },
    { icon: FileJson, label: t('credentials.clientFile'), name: client?.name ?? token?.clientIdHash + '.json', selected: !!client },
  ]
  return (
    <div className="divide-y divide-hairline px-4 text-[13px]" aria-live="polite">
      {rows.map(({ icon: Icon, label, name, selected }) => (
        <div key={label} className="flex items-center gap-3 py-3">
          <Icon className={selected ? 'size-4 shrink-0 text-ok' : 'size-4 shrink-0 text-warn'} aria-hidden />
          <div className="min-w-0">
            <span className="font-medium text-ink">{label}</span>
            <span className={selected ? 'ml-2 text-ok' : 'ml-2 text-warn'}>
              {t(selected ? 'credentials.fileSelected' : 'credentials.fileNeeded')}
            </span>
            <code className="block select-all break-all text-xs text-ink-2">{name}</code>
          </div>
        </div>
      ))}
      {token && client && (
        <div className="flex items-start gap-2 py-3 text-ok">
          <CheckCircle2 className="mt-0.5 size-4 shrink-0" aria-hidden />
          <div>
            <p>{t('credentials.filesMatched')}</p>
            <p className="mt-1 break-words text-xs text-ink-2">
              {['IdC', token.authRegion, t(token.profileArn ? 'credentials.profileProvided' : 'credentials.autoProfile')].filter(Boolean).join(' · ')}
            </p>
          </div>
        </div>
      )}
    </div>
  )
}

const paths = [
  ['Windows', '%USERPROFILE%\\.aws\\sso\\cache'],
  ['macOS', '~/.aws/sso/cache'],
]

export function KiroFileHelp() {
  const { t } = useTranslation()
  return (
    <details className="group text-xs text-ink-2">
      <summary className="flex w-fit cursor-pointer items-center gap-1.5 py-1.5 text-brand-ink">
        <CircleHelp className="size-3.5" aria-hidden />
        {t('credentials.kiroFilesHelp')}
        <ChevronDown className="size-3.5 group-open:rotate-180" aria-hidden />
      </summary>
      <p className="mb-1 leading-relaxed">{t('credentials.kiroFilesGuide')}</p>
      {paths.map(([os, path]) => (
        <div key={os} className="flex flex-wrap items-center gap-x-2 py-0.5">
          <span className="w-16">{os}</span>
          <code className="select-all break-all">{path}</code>
          <Button type="button" variant="ghost" size="sm" className="ml-auto h-7 gap-1.5 px-2 text-xs"
            onClick={async () => {
              try {
                await copyToClipboard(path)
                toast.success(t('credentials.pathCopied'))
              } catch {
                toast.error(t('credentials.copyManually'))
              }
            }}>
            <Copy className="size-3.5" aria-hidden />{t('credentials.copyPath')}
          </Button>
        </div>
      ))}
    </details>
  )
}
