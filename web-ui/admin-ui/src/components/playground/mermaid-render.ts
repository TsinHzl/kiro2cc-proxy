// Copyright (c) 2026 Harllan He. Licensed under MIT.
import mermaid from 'mermaid'

/**
 * mermaid 及其图表依赖（d3 / cytoscape / elkjs 等）体积远大于 highlight.js，
 * 本模块只经动态 import 进入对话页，构建时单独拆为懒加载 chunk。
 *
 * 模型输出属于不可信内容：securityLevel 固定 strict（渲染结果经内部 DOMPurify 清洗），
 * suppressErrorRendering 关闭语法错误时的错误占位图，失败时抛错交由调用方回退源码展示。
 */
const FONT_FAMILY = '"IBM Plex Sans", "PingFang SC", "Hiragino Sans GB", system-ui, sans-serif'

let nextId = 0
// mermaid.initialize 修改全局配置、render 串行排队：同一队列内先 initialize 再 render，
// 避免主题切换与并发渲染交错
let queue: Promise<unknown> = Promise.resolve()

function enqueue<T>(task: () => Promise<T>): Promise<T> {
  const run = queue.then(task, task)
  queue = run.then(
    () => undefined,
    () => undefined,
  )
  return run
}

export type MermaidTheme = 'light' | 'dark'

/** 渲染 mermaid 源码为 SVG 字符串；语法错误或渲染失败时抛错 */
export function renderMermaid(code: string, theme: MermaidTheme): Promise<string> {
  return enqueue(async () => {
    mermaid.initialize({
      startOnLoad: false,
      securityLevel: 'strict',
      suppressErrorRendering: true,
      theme: theme === 'dark' ? 'dark' : 'default',
      fontFamily: FONT_FAMILY,
    })
    const { svg } = await mermaid.render(`admin-mermaid-${++nextId}`, code)
    return svg
  })
}
