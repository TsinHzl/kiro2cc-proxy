// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Check, Copy } from 'lucide-react'
import { ICON_BTN } from '@/components/table-kit'
import { copyToClipboard } from '@/lib/clipboard'
import { toast } from '@/lib/toast'
import { cn } from '@/lib/utils'

/** 与 `text-[11px] leading-relaxed` 的多行文本并排：图标居中于首行（行高 17.875px 对 27px 按钮） */
export const COPY_BTN_BESIDE_TEXT = '-mt-[4.5px]'

/** 行内图标复制按钮：成功后 2s 内换成对勾，失败 toast 提示手动复制 */
export function CopyButton({ text, label, className }: { text: string; label: string; className?: string }) {
  const { t } = useTranslation()
  const [copied, setCopied] = useState(false)
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null)

  // 卸载时清理定时器，避免组件已卸载后仍触发 setState
  useEffect(() => {
    return () => {
      if (timerRef.current) clearTimeout(timerRef.current)
    }
  }, [])

  const handleCopy = async () => {
    try {
      await copyToClipboard(text)
      setCopied(true)
      if (timerRef.current) clearTimeout(timerRef.current)
      timerRef.current = setTimeout(() => setCopied(false), 2000)
    } catch {
      // copyToClipboard 内部已做降级；仍失败时提示手动复制
      toast.error(t('common.copyFailed'))
    }
  }

  const caption = copied ? t('common.copied') : label
  return (
    <button
      type="button"
      className={cn(ICON_BTN, className)}
      title={caption}
      aria-label={caption}
      onClick={() => void handleCopy()}
    >
      {copied ? <Check className="size-[15px] text-ok" /> : <Copy className="size-[15px]" />}
    </button>
  )
}
