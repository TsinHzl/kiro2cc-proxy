// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useRef } from 'react'

/** 多入口受控弹窗没有固定的 DialogTrigger，关闭时回到实际触发按钮。 */
export function useDialogReturnFocus() {
  const openerRef = useRef<HTMLButtonElement | null>(null)

  return {
    onOpenAutoFocus() {
      const active = document.activeElement
      openerRef.current = active instanceof HTMLButtonElement ? active : null
    },
    onCloseAutoFocus(event: Event) {
      const opener = openerRef.current
      openerRef.current = null
      if (!opener?.isConnected || document.activeElement !== document.body) return
      event.preventDefault()
      opener.focus()
    },
  }
}
