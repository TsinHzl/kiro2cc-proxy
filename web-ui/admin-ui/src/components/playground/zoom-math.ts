// Copyright (c) 2026 Harllan He. Licensed under MIT.

/** 缩放上下限：1× 为适应窗口，4× 为最大放大倍率 */
export const MIN_SCALE = 1
export const MAX_SCALE = 4

/** 视图变换状态：scale 为缩放倍率，x / y 为平移量（屏幕像素） */
export interface View {
  scale: number
  x: number
  y: number
}

/** 图片变换后的包围盒（getBoundingClientRect 的最小子集） */
export interface RectLike {
  left: number
  top: number
  width: number
  height: number
}

const clampScale = (scale: number) => Math.min(MAX_SCALE, Math.max(MIN_SCALE, scale))

/** 以 (anchorX, anchorY) 为锚点缩放，保持锚点处的图像内容不动；缩回 1× 时清零平移 */
export function computeZoomAt(view: View, rect: RectLike, anchorX: number, anchorY: number, factor: number): View {
  const nextScale = clampScale(view.scale * factor)
  if (nextScale === view.scale) return view
  const k = nextScale / view.scale
  // rect 为 transform 后的包围盒：布局中心 = 变换后中心 − 当前平移量
  const centerX = rect.left + rect.width / 2 - view.x
  const centerY = rect.top + rect.height / 2 - view.y
  const px = anchorX - centerX
  const py = anchorY - centerY
  return nextScale === MIN_SCALE
    ? { scale: nextScale, x: 0, y: 0 }
    : { scale: nextScale, x: px - (px - view.x) * k, y: py - (py - view.y) * k }
}

/** 围绕图片中心缩放并清零平移，保证图片始终居中；倍率与平移都没变化时返回原引用 */
export function computeCenteredZoom(view: View, factor: number): View {
  const nextScale = clampScale(view.scale * factor)
  if (nextScale === view.scale && view.x === 0 && view.y === 0) return view
  return { scale: nextScale, x: 0, y: 0 }
}

/** 按视口尺寸夹取平移：图片边缘最多与视口边缘对齐；图片小于视口时不允许平移 */
export function clampPan(view: View, rect: RectLike, viewportWidth: number, viewportHeight: number): View {
  const maxX = Math.max(0, (rect.width - viewportWidth) / 2)
  const maxY = Math.max(0, (rect.height - viewportHeight) / 2)
  const x = Math.min(maxX, Math.max(-maxX, view.x))
  const y = Math.min(maxY, Math.max(-maxY, view.y))
  return x === view.x && y === view.y ? view : { scale: view.scale, x, y }
}

/** 指针位移是否达到拖拽阈值（false 视为点击） */
export function isDragMove(dx: number, dy: number, threshold: number): boolean {
  return Math.hypot(dx, dy) >= threshold
}
