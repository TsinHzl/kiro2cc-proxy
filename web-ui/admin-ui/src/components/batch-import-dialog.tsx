// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useRef, useState } from 'react'
import { toast } from '@/lib/toast'
import { useTranslation } from 'react-i18next'
import {
  CheckCircle2,
  XCircle,
  AlertCircle,
  Loader2,
  Braces,
  Eraser,
  Download,
  FolderOpen,
  Lightbulb,
} from 'lucide-react'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogFooter,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { useCredentials, useAddCredential, useSetDisabled } from '@/hooks/use-credentials'
import { useDialogReturnFocus } from '@/hooks/use-dialog-return-focus'
import { getCredentialBalance } from '@/api/credentials'
import { KAM_RELEASES_URL } from '@/lib/constants'
import {
  extractAccountItems, importBatch, parseCredentials, splitCorrections, verifyAccount,
  type CredentialInput, type VerificationResult,
} from '@/lib/batch-import'
import { KiroFileHelp, KiroFileSummary } from '@/components/kiro-import-files'
import { pairKiroFiles, suggestCommaFix, toIdcCredential, type KiroFiles } from '@/lib/kiro-import'

interface BatchImportDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
}

const MAX_FILE_SIZE = 2 * 1024 * 1024

export function BatchImportDialog({ open, onOpenChange }: BatchImportDialogProps) {
  const { t } = useTranslation()
  const focusProps = useDialogReturnFocus()
  const [jsonInput, setJsonInput] = useState('')
  const [kiro, setKiro] = useState<KiroFiles>()
  const [inputError, setInputError] = useState('')
  const [commaFix, setCommaFix] = useState<ReturnType<typeof suggestCommaFix>>()
  const [reading, setReading] = useState(false)
  const readId = useRef(0)
  const bodyRef = useRef<HTMLDivElement>(null)
  const native = kiro && toIdcCredential(kiro)
  const pending = !!kiro && !native
  const [importing, setImporting] = useState(false)
  const [progress, setProgress] = useState({ current: 0, total: 0 })
  const [results, setResults] = useState<VerificationResult[]>([])
  const [correctionIndices, setCorrectionIndices] = useState<number[]>([])
  const correctionHint = t('credentials.correctionCount', { count: correctionIndices.length })
  const showEditor = !results.length || correctionIndices.length > 0
  const [dragActive, setDragActive] = useState(false)

  const fileInputRef = useRef<HTMLInputElement>(null)
  const codeBoxRef = useRef<HTMLDivElement>(null)

  const { data: existingCredentials, refetch: refetchCredentials } = useCredentials()
  const { mutateAsync: addCredential } = useAddCredential()
  const { mutateAsync: setDisabled } = useSetDisabled()

  const actions = { t, addCredential, getBalance: getCredentialBalance, setDisabled }

  const clearInput = () => {
    readId.current++
    setReading(false)
    setKiro(undefined)
    setCommaFix(undefined)
    setInputError('')
    setJsonInput('')
    setDragActive(false)
  }

  const resetForm = () => {
    clearInput()
    setProgress({ current: 0, total: 0 })
    setCorrectionIndices([])
    setResults([])
  }

  const reportInvalidJson = () => {
    const fix = suggestCommaFix(jsonInput)
    setCommaFix(fix)
    setInputError(fix ? t('credentials.extraComma', { line: fix.line }) : t('credentials.invalidImportJson'))
  }

  const handleBatchImport = async () => {
    if (importing || reading || pending || inputError || !showEditor) return
    let credentials: CredentialInput[]
    try {
      credentials = native ? [native] : parseCredentials(JSON.parse(jsonInput))
    } catch {
      // JSON.parse 的异常可能含令牌片段，不回显原文。
      reportInvalidJson()
      return
    }
    try {
      if (!credentials.length) {
        setInputError(t('credentials.toastNoImportable'))
        return
      }

      // 粘贴单份原生登录信息时也要补齐客户端文件，不能按 Social 账号发送。
      if (!native && correctionIndices.length <= 1 && credentials.length === 1 && 'clientIdHash' in credentials[0]) {
        const pair = pairKiroFiles([{ name: '', data: credentials[0] }])
        if (pair) {
          if (pair.files.token) {
            setKiro(pair.files)
            setJsonInput('')
          }
          if (pair.issue) setInputError(t(`credentials.kiroIssue.${pair.issue}`))
          return
        }
      }

      setImporting(true)
      const total = credentials.length
      const completed = await importBatch(
        { inputs: credentials, indices: correctionIndices, retained: results },
        existingCredentials?.credentials ?? [],
        actions,
        (rows, current) => {
          if (current === 0) setCorrectionIndices([])
          setResults(rows)
          setProgress({ current, total })
        },
      )
      if (!completed) {
        setInputError(correctionHint)
        return
      }
      if (completed.some(row => row.status === 'creation_unknown')) {
        void refetchCredentials()
      }
      if (completed.every(row => row.status === 'verified')) {
        toast.success(t('credentials.toastImportVerifySuccess', { count: completed.length }))
      }
    } finally {
      setImporting(false)
    }
  }

  const getStatusIcon = (status: VerificationResult['status']) => {
    switch (status) {
      case 'pending':
        return <div className="w-5 h-5 rounded-full border-2 border-hairline-2" />
      case 'verifying':
        return <Loader2 className="w-5 h-5 animate-spin text-brand" />
      case 'verified':
        return <CheckCircle2 className="w-5 h-5 text-ok" />
      case 'added_unverified':
        return <AlertCircle className="w-5 h-5 text-warn" />
      case 'creation_unknown':
      case 'activation_unknown':
        return <AlertCircle className="w-5 h-5 text-danger" />
      case 'duplicate':
        return <AlertCircle className="w-5 h-5 text-warn" />
      case 'failed':
        return <XCircle className="w-5 h-5 text-danger" />
    }
  }

  const getStatusText = (result: VerificationResult) => {
    switch (result.status) {
      case 'pending':
        return t('credentials.statusPending')
      case 'verifying':
        return t('credentials.statusVerifying')
      case 'verified':
        return t('credentials.statusVerified')
      case 'added_unverified':
        return t('credentials.statusAddedUnverified')
      case 'creation_unknown':
        return t('credentials.statusCreationUnknown')
      case 'activation_unknown':
        return t('credentials.statusActivationUnknown')
      case 'duplicate':
        return t('credentials.statusDuplicate')
      case 'failed':
        return t('credentials.statusFailedNotCreated')
    }
  }

  const handleFormat = () => {
    try {
      setJsonInput(JSON.stringify(JSON.parse(jsonInput), null, 2))
      setInputError('')
    } catch {
      reportInvalidJson()
    }
  }

  const readUploadedFiles = async (fileList: File[]) => {
    if (!fileList.length || importing || reading || !showEditor) return
    const id = ++readId.current
    setReading(true)
    setCommaFix(undefined)
    const files = []
    const skipped = []
    for (const file of fileList) {
      if ((!/\.json$/i.test(file.name) && file.type !== 'application/json') || file.size > MAX_FILE_SIZE) {
        skipped.push(file.name)
        continue
      }
      try {
        const text = await file.text()
        files.push({ name: file.name, text, data: JSON.parse(text) as unknown })
      } catch {
        skipped.push(file.name)
      }
    }
    if (id !== readId.current) return
    setReading(false)
    if (skipped.length) {
      setInputError(t('credentials.importFilesSkipped', {
        count: skipped.length, names: skipped.join(', '),
      }))
      return
    }

    // 单次补选保留已有文件。重新选择整对文件时不混用之前的选择。
    const pair = pairKiroFiles(files, pending && files.length === 1 ? kiro : undefined)
    const items = pair ? [] : files.flatMap(file => extractAccountItems(file.data))
    if (correctionIndices.length && (pair ? 1 : items.length) !== correctionIndices.length) {
      setInputError(correctionHint)
      return
    }
    setInputError(pair?.issue ? t(`credentials.kiroIssue.${pair.issue}`) : '')
    if (pair) {
      setKiro(pair.files.token || pair.files.client ? pair.files : undefined)
      setJsonInput('')
      return
    }

    setKiro(undefined)
    if (files.length === 1) {
      setJsonInput(files[0].text)
    } else {
      setJsonInput(JSON.stringify(items, null, 2))
      toast.info(t('credentials.importFilesMerged', { files: files.length, count: items.length }))
    }
  }

  const failed = results.filter(r => r.status === 'failed')
  const problem = showEditor ? undefined : results.find(r => r.status === 'failed')
    ?? results.find(r => r.status === 'creation_unknown')
    ?? results.find(r => r.status === 'added_unverified' || r.status === 'activation_unknown')
    ?? results.find(r => r.status === 'duplicate')
  const message = inputError || (pending
    ? t(kiro?.token ? 'credentials.needClient' : 'credentials.needToken')
    : problem?.error)
  const entryLabel = (row: VerificationResult) => row.credentialId
    ? t('credentials.importEntryWithId', { index: row.index, id: row.credentialId })
    : t('credentials.importEntry', { index: row.index })
  const noticeTitle = inputError ? t('credentials.inputInvalid')
    : pending ? t('credentials.incompletePair')
    : problem ? t('credentials.resultProblem', { entry: entryLabel(problem), status: getStatusText(problem) }) : ''
  const warning = !inputError && (pending || problem?.status === 'duplicate')
  useEffect(() => {
    if (message && bodyRef.current) bodyRef.current.scrollTop = 0
  }, [message, importing])

  // 已入库账号（包括未验活、启用状态未知）不能再次提交。
  const editFailed = () => {
    const { inputs: retry, retained, indices } = splitCorrections(results)
    if (!kiro) {
      const pair = retry.length === 1 && pairKiroFiles([{ name: '', data: retry[0] }])
      if (pair && pair.files.token) {
        setKiro(pair.files)
        setJsonInput('')
      } else {
        setJsonInput(JSON.stringify(retry, null, 2))
      }
    }
    setResults(retained)
    setCorrectionIndices(indices)
    setProgress({ current: 0, total: 0 })
    setInputError('')
  }

  const retryVerification = async (item: VerificationResult) => {
    if (importing || reading || !item.credentialId || item.status !== 'added_unverified') return
    setImporting(true)
    try {
      const verification = await verifyAccount(item, actions)
      setResults(prev => prev.map(r => r === item ? verification : r))
    } finally {
      setImporting(false)
    }
  }

  const handleSelectFile = () => {
    fileInputRef.current?.click()
  }

  const handleFileChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const files = Array.from(e.target.files ?? [])
    e.target.value = ''
    void readUploadedFiles(files)
  }

  const handleDragEnter = (e: React.DragEvent) => {
    e.preventDefault()
    if (importing) return
    setDragActive(true)
  }

  const handleDragOver = (e: React.DragEvent) => {
    e.preventDefault()
    if (importing) return
    setDragActive(true)
  }

  const handleDragLeave = (e: React.DragEvent) => {
    e.preventDefault()
    // 仅当离开整个容器（而非进入内部子元素）时取消高亮
    if (!codeBoxRef.current?.contains(e.relatedTarget as Node)) {
      setDragActive(false)
    }
  }

  const handleDrop = (e: React.DragEvent) => {
    e.preventDefault()
    setDragActive(false)
    if (importing) return
    void readUploadedFiles(Array.from(e.dataTransfer.files ?? []))
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(newOpen) => {
        // 关闭时清空表单（但不在导入过程中清空）
        if (!newOpen && importing) return
        if (!newOpen) {
          resetForm()
        }
        onOpenChange(newOpen)
      }}
    >
      <DialogContent className="sm:max-w-2xl max-h-[80vh] flex flex-col" {...focusProps}>
        <DialogHeader>
          {/* 窄屏徽章过长会顶到右上角绝对定位的关闭按钮：允许换行并为按钮预留宽度 */}
          <DialogTitle className="flex flex-wrap items-center gap-x-2.5 gap-y-1.5 pr-7">
            {t('credentials.batchImportDialogTitle')}
            <span className="rounded-[8px] border border-transparent bg-brand-soft px-3 py-2 text-[11px] font-medium tracking-[0.2px] text-brand">
              {t('credentials.importBadge')}
            </span>
          </DialogTitle>
        </DialogHeader>

        {message && !importing && (
          <div
            role={warning ? 'status' : 'alert'}
            className={`flex max-h-[28vh] shrink-0 items-start gap-2.5 overflow-y-auto rounded-lg border-l-4 p-3 text-[13px] ${warning
              ? 'border-warn bg-warn-soft text-warn' : 'border-danger bg-danger-soft text-danger'}`}
          >
            <AlertCircle className="mt-0.5 size-5 shrink-0" aria-hidden />
            <div className="min-w-0 space-y-1.5 [overflow-wrap:anywhere]">
              <p className="font-semibold">{noticeTitle}</p>
              <p>{message}</p>
              {commaFix ? (
                <Button size="sm" variant="outline" onClick={() => {
                  setJsonInput(commaFix.corrected)
                  setCommaFix(undefined)
                  setInputError('')
                }}>
                  {t('credentials.removeComma')}
                </Button>
              ) : pending || inputError ? (
                <Button size="sm" variant="outline" onClick={handleSelectFile} disabled={reading || importing}>
                  {t(pending ? 'credentials.selectMissingFile' : 'credentials.reselectFiles')}
                </Button>
              ) : failed.length ? (
                <Button size="sm" variant="outline" onClick={editFailed}>
                  {t('credentials.editFailed', { count: failed.length })}
                </Button>
              ) : problem?.status === 'added_unverified' && (
                <Button size="sm" variant="outline" onClick={() => retryVerification(problem)}>
                  {t('credentials.retryQuota')}
                </Button>
              )}
            </div>
          </div>
        )}

        <div ref={bodyRef} className="min-h-0 flex-1 overflow-y-auto space-y-4 pb-4">
          <div className="space-y-2" hidden={!showEditor}>
            {correctionIndices.length > 1 && !inputError && (
              <p className="text-xs text-ink-2">{correctionHint}</p>
            )}
            {/* 快捷工具栏 */}
            <div className="flex flex-wrap items-center justify-between gap-y-1">
              <label className="text-[11.5px] font-medium text-ink-2">
                {t(kiro ? 'credentials.kiroFiles' : 'credentials.jsonFormatAccountsLabel')}
              </label>
              <div className="flex flex-wrap items-center gap-1">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="h-7 gap-1.5 rounded-[8px] bg-brand-soft px-2.5 text-[11.5px] font-medium text-brand shadow-[inset_0_0_0_0.5px_var(--brand-line)] transition-all hover:bg-[color-mix(in_srgb,var(--brand-soft)_55%,var(--surface-3))] focus-visible:ring-1 focus-visible:ring-brand active:scale-[0.985] disabled:pointer-events-none disabled:opacity-50 [&_svg]:size-3.5 [&_svg]:text-brand"
                  onClick={handleSelectFile}
                  disabled={reading || importing}
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  {t('credentials.importSelectFile')}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="h-7 gap-1.5 px-2 text-[11.5px] text-ink-2"
                  onClick={handleFormat}
                  disabled={reading || importing || !jsonInput.trim()}
                >
                  <Braces className="h-3.5 w-3.5" />
                  {t('credentials.importToolbarFormat')}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="h-7 gap-1.5 px-2 text-[11.5px] text-ink-2"
                  onClick={clearInput}
                  disabled={importing || (!reading && !kiro && !jsonInput && !inputError)}
                >
                  <Eraser className="h-3.5 w-3.5" />
                  {t('credentials.importToolbarClear')}
                </Button>
              </div>
            </div>

            {/* Dropzone：输入区容器，支持拖拽 .json 文件 */}
            <div
              ref={codeBoxRef}
              onDragEnter={handleDragEnter}
              onDragOver={handleDragOver}
              onDragLeave={handleDragLeave}
              onDrop={handleDrop}
              className={`relative rounded-[8px] border-[0.5px] bg-surface-2 transition-colors focus-within:border-brand ${
                dragActive ? 'border-brand' : 'border-hairline-2'
              }`}
            >
              {kiro ? <KiroFileSummary files={kiro} /> : (
                <textarea
                  placeholder={t('credentials.batchImportPlaceholder')}
                  value={jsonInput}
                  onChange={(e) => {
                    setJsonInput(e.target.value)
                    setCommaFix(undefined)
                    setInputError('')
                  }}
                  aria-label={t('credentials.jsonFormatAccountsLabel')}
                  aria-invalid={!!inputError}
                  disabled={reading || importing}
                  spellCheck={false}
                  className="h-[250px] w-full resize-none rounded-[8px] bg-transparent px-3 py-2.5 font-mono text-[12px] leading-[1.6] text-ink outline-none placeholder:text-ink-3 disabled:cursor-not-allowed disabled:opacity-50"
                />
              )}

              {/* 拖拽悬停覆盖层 */}
              {dragActive && (
                <div className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-[8px] border-2 border-dashed border-brand bg-brand/5">
                  <div className="flex flex-col items-center gap-2">
                    <Download className="h-6 w-6 animate-bounce text-brand" />
                    <span className="text-[13px] font-medium text-brand">
                      {t('credentials.importDropOverlay')}
                    </span>
                  </div>
                </div>
              )}

              <input
                ref={fileInputRef}
                type="file"
                multiple
                accept=".json,application/json"
                className="hidden"
                onChange={handleFileChange}
                disabled={reading || importing}
              />
            </div>

            <KiroFileHelp />
            {!message && (
              <div className="flex items-center gap-2 rounded-md border border-transparent bg-warn-soft px-3 py-2">
                <Lightbulb className="h-3.5 w-3.5 shrink-0 text-warn" />
                <p className="text-[11px] font-medium leading-[1.55] text-warn">
                  {t('credentials.batchImportHint')}
                </p>
              </div>
            )}
          </div>

          {results.length > 0 && (
            <>
              {/* 进度条 */}
              {importing && progress.total > 0 && progress.current < progress.total && <div className="space-y-2">
                <div className="flex justify-between text-sm">
                  <span>{t('credentials.verifyingProgressLabel')}</span>
                  <span>{progress.current} / {progress.total}</span>
                </div>
                <div className="h-1 w-full overflow-hidden rounded-[3px] bg-track">
                  <div
                    className="h-full rounded-[3px] bg-brand transition-all"
                    style={{ width: `${(progress.current / progress.total) * 100}%` }}
                  />
                </div>
                <div className="text-[11px] text-ink-3">
                  {t('credentials.processingAccountProgress', { current: progress.current + 1, total: progress.total })}
                </div>
              </div>}

              {results.length > 1 && (
                <div className="flex flex-wrap gap-3 text-sm">
                  {([
                    ['verified', 'statSuccessLabel', 'text-ok'],
                    ['added_unverified', 'statUnverifiedLabel', 'text-warn'],
                    ['creation_unknown', 'statusCreationUnknown', 'text-danger'],
                    ['activation_unknown', 'statActivationUnknownLabel', 'text-danger'],
                    ['duplicate', 'statDuplicateLabel', 'text-warn'],
                    ['failed', 'statFailedLabel', 'text-danger'],
                  ] as const).map(([status, key, color]) => {
                    const count = results.filter(r => r.status === status).length
                    return count > 0 && <span key={status} className={color}>{t(`credentials.${key}`)} · {count}</span>
                  })}
                </div>
              )}

              {/* 结果列表 */}
              <div className="divide-y-[0.5px] divide-hairline rounded-[8px] border border-transparent">
                {results.map((result) => (
                  <div key={result.index} className="p-3">
                    <div className="flex items-start gap-3">
                      {getStatusIcon(result.status)}
                      <div className="flex-1 min-w-0">
                        <div className="flex items-center gap-2">
                          <span className="text-sm font-medium">
                            {entryLabel(result)}
                            {result.email && <span className="ml-2 break-all">{result.email}</span>}
                          </span>
                          <span className="text-[11px] text-ink-3">
                            {getStatusText(result)}
                          </span>
                        </div>
                        {result.usage && (
                          <div className="mt-1 text-[11px] text-ink-3">
                            {t('credentials.usageLabel', { usage: result.usage })}
                          </div>
                        )}
                        {result.error && result !== problem && (
                          <div className="mt-1 text-xs text-danger [overflow-wrap:anywhere]">
                            {result.error}
                          </div>
                        )}
                        {result.status === 'added_unverified' && result !== problem && (
                          <Button size="sm" variant="outline" disabled={importing || reading} onClick={() => retryVerification(result)}>
                            {t('credentials.retryQuota')}
                          </Button>
                        )}
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            </>
          )}
        </div>

        <DialogFooter className="sm:justify-between">
          {showEditor && (
            <Button
              type="button"
              variant="outline"
              onClick={() => window.open(KAM_RELEASES_URL, '_blank', 'noopener,noreferrer')}
            >
              {t('credentials.downloadKamButton')}
            </Button>
          )}
          <div className="flex flex-col-reverse gap-2 sm:ml-auto sm:flex-row">
            <Button
              type="button"
              variant="outline"
              onClick={() => {
                onOpenChange(false)
                resetForm()
              }}
              disabled={importing}
            >
              {importing ? t('credentials.verifyingButton') : !showEditor ? t('common.close') : t('common.cancel')}
            </Button>
            {showEditor && (
              <Button
                type="button"
                onClick={handleBatchImport}
                disabled={importing || reading || !!inputError || (kiro ? !!pending : !jsonInput.trim())}
              >
                {importing && <Loader2 className="h-4 w-4 animate-spin" />}
                {t('credentials.startImportVerifyButton')}
              </Button>
            )}
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
