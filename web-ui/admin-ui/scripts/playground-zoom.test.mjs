// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'

const { MAX_SCALE, MIN_SCALE, clampPan, computeCenteredZoom, computeZoomAt, isDragMove } = await import(
  '../src/components/playground/zoom-math.ts'
)

/** 800×600 的图片居中于 1200×800 视口时的变换后包围盒 */
const rect = { left: 200, top: 100, width: 800, height: 600 }
const layoutCenterX = rect.left + rect.width / 2
const layoutCenterY = rect.top + rect.height / 2

test('computeZoomAt 保持锚点处的图像内容不动', () => {
  const view = { scale: 1, x: 0, y: 0 }
  const anchorX = 500
  const anchorY = 300
  const next = computeZoomAt(view, rect, anchorX, anchorY, 2)
  // 屏幕点 = 布局中心 + 图像坐标 × scale + 平移，反解图像坐标应保持不变
  const uBeforeX = (anchorX - layoutCenterX - view.x) / view.scale
  const uAfterX = (anchorX - layoutCenterX - next.x) / next.scale
  const uBeforeY = (anchorY - layoutCenterY - view.y) / view.scale
  const uAfterY = (anchorY - layoutCenterY - next.y) / next.scale
  assert.ok(Math.abs(uBeforeX - uAfterX) < 1e-9)
  assert.ok(Math.abs(uBeforeY - uAfterY) < 1e-9)
})

test('computeZoomAt 达到缩放上下限时返回原引用', () => {
  const atMax = { scale: MAX_SCALE, x: 0, y: 0 }
  assert.equal(computeZoomAt(atMax, rect, 500, 300, 1.5), atMax)
  const atMin = { scale: MIN_SCALE, x: 10, y: 20 }
  assert.equal(computeZoomAt(atMin, rect, 500, 300, 0.8), atMin)
})

test('computeZoomAt 缩回 1× 时清零平移', () => {
  const next = computeZoomAt({ scale: 1.5, x: 30, y: -40 }, rect, 500, 300, 0.5)
  assert.deepEqual(next, { scale: 1, x: 0, y: 0 })
})

test('computeCenteredZoom 居中缩放并清零平移', () => {
  assert.deepEqual(computeCenteredZoom({ scale: 1, x: 12, y: -8 }, 1.5), { scale: 1.5, x: 0, y: 0 })
})

test('computeCenteredZoom 到达上限时仍归零平移', () => {
  assert.deepEqual(computeCenteredZoom({ scale: MAX_SCALE, x: 5, y: 5 }, 1.5), { scale: MAX_SCALE, x: 0, y: 0 })
  const stable = { scale: MAX_SCALE, x: 0, y: 0 }
  assert.equal(computeCenteredZoom(stable, 1.5), stable)
})

test('clampPan 限制平移不超出视口', () => {
  // 变换后图片 1600×1200，视口 1200×800：最大平移 ±200
  const big = { left: -200, top: -100, width: 1600, height: 1200 }
  assert.deepEqual(clampPan({ scale: 2, x: 900, y: -900 }, big, 1200, 800), { scale: 2, x: 200, y: -200 })
  // 图片小于视口时不允许平移
  assert.deepEqual(clampPan({ scale: 1, x: 30, y: 40 }, rect, 1200, 800), { scale: 1, x: 0, y: 0 })
})

test('isDragMove 按阈值区分点击与拖拽', () => {
  assert.equal(isDragMove(3, 0, 4), false)
  assert.equal(isDragMove(4, 0, 4), true)
  assert.equal(isDragMove(3, 3, 4), true)
})
