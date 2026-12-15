// Copyright (c) 2026 Harllan He. Licensed under MIT.
export type MermaidTheme = 'light' | 'dark'

/**
 * 用 pele 把 mermaid 源码渲染为 SVG 字符串（约 1 MB，远小于 mermaid 的 5 MB+）。
 * 本模块只经动态 import 进入对话页，pele 各图表解析器由 `pele/lazy` 按图表类型
 * 动态加载，不会随对话页首屏拉取。
 *
 * 模型输出属于不可信内容：pele 转义图表文本、过滤链接与样式并限制输入/输出大小；
 * 这里额外关闭 chart `click` 外链与图片引用。语法错误或不支持的图表类型直接抛错，
 * 由调用方回退源码展示。
 *
 * pele 的颜色全部走 `--pele-*` CSS 变量（映射见 index.css 的 .mermaid-diagram 规则），
 * 主题切换时无需重新渲染，theme 参数仅为保持调用方签名一致。
 */
const RENDER_OPTIONS = {
  links: false,
  images: false,
  fontFamily: '"IBM Plex Sans", "PingFang SC", "Hiragino Sans GB", system-ui, sans-serif',
  fontSize: 13,
}

/** 渲染 mermaid 源码为 SVG 字符串；语法错误或不支持的图表类型时抛错 */
export async function renderMermaid(code: string, _theme: MermaidTheme): Promise<string> {
  const { renderAsync } = await import('pele/lazy')
  const result = await renderAsync(code, RENDER_OPTIONS)
  return result.svg
}
