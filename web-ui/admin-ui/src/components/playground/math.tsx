// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { memo, useEffect, useMemo, useState } from 'react'

type Renderer = (tex: string, display: boolean) => string

let renderer: Renderer | null = null
let loading: Promise<Renderer | null> | null = null

// KaTeX 体积较大，仅在首次出现公式时加载；加载失败后允许下次重试
function loadRenderer(): Promise<Renderer | null> {
  loading ??= import('./katex-render').then(
    (m) => (renderer = m.renderMath),
    () => {
      loading = null
      return null
    },
  )
  return loading
}

export const MathView = memo(function MathView({ tex, display }: { tex: string; display: boolean }) {
  const [render, setRender] = useState<Renderer | null>(() => renderer)

  useEffect(() => {
    if (render) return
    let live = true
    void loadRenderer().then((r) => {
      if (live && r) setRender(() => r)
    })
    return () => {
      live = false
    }
  }, [render])

  const html = useMemo(() => {
    if (!render) return null
    try {
      return render(tex, display)
    } catch {
      return null
    }
  }, [render, tex, display])

  if (html === null) {
    return display ? (
      <div className="my-3 overflow-x-auto font-mono text-[12.5px] text-ink-2">{tex}</div>
    ) : (
      <code className="rounded-[4px] bg-surface-3 px-1 py-px font-mono text-[0.9em] text-ink">{tex}</code>
    )
  }
  return display ? (
    <div className="my-3 overflow-x-auto overflow-y-hidden text-center" dangerouslySetInnerHTML={{ __html: html }} />
  ) : (
    <span dangerouslySetInnerHTML={{ __html: html }} />
  )
})
