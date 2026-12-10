// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useState } from 'react'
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
  // 记录「已复制的那段文本」而非布尔值：text 变化（如重新生成授权链接）时对勾立即失效；
  // 每次成功都换新对象，2s 倒计时从最后一次复制起算
  const [lastCopy, setLastCopy] = useState<{ text: string } | null>(null)
  const copied = lastCopy?.text === text

  // 定时器随状态声明，卸载时由 React 统一清理；await 期间已卸载则状态写不进，也不会留下定时器
  useEffect(() => {
    if (!lastCopy) return
    const timer = setTimeout(() => setLastCopy(null), 2000)
    return () => clearTimeout(timer)
  }, [lastCopy])

  const handleCopy = async () => {
    try {
      await copyToClipboard(text)
      setLastCopy({ text })
    } catch {
      // copyToClipboard 内部已做降级；仍失败时提示手动复制
      toast.error(t('common.copyFailed'))
    }
  }

  // 名称保持稳定：焦点留在按钮上时读屏不播报名称变化，结果改由 live region 播报
  const caption = copied ? t('common.copied') : label
  return (
    <>
      <button
        type="button"
        className={cn(ICON_BTN, className)}
        title={caption}
        aria-label={label}
        onClick={() => void handleCopy()}
      >
        {copied ? (
          <Check className="size-[15px] text-ok" aria-hidden="true" />
        ) : (
          <Copy className="size-[15px]" aria-hidden="true" />
        )}
      </button>
      {/* sr-only 为绝对定位，不参与父级 flex 布局 */}
      <span className="sr-only" role="status">
        {copied ? t('common.copied') : ''}
      </span>
    </>
  )
}
