// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { useEffect, useRef, useState, type PointerEvent } from 'react'
import { ChevronLeft, ChevronRight } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { MIN_SCALE, clampPan, computeCenteredZoom, computeZoomAt, isDragMove, type RectLike } from './zoom-math'

/** 滚轮每格缩放倍率 */
const WHEEL_ZOOM_FACTOR = 1.15
/** 点击（左半区 / 右半区）缩放倍率 */
const CLICK_ZOOM_FACTOR = 1.5
/** 指针位移小于该值视为点击，否则视为拖拽平移 */
const CLICK_MOVE_THRESHOLD = 4

/** 鼠标相对图片垂直中线的位置：左半区缩小，右半区放大 */
type ZoomSide = 'out' | 'in'

interface LightboxImage {
  src: string
  alt: string
}

interface ImageLightboxProps {
  /** 消息中的全部图片（用于左右切换） */
  images: LightboxImage[]
  /** 当前预览索引；null 表示关闭 */
  index: number | null
  onIndexChange: (index: number) => void
  onClose: () => void
}

/** 对话页图片放大查看：支持滚轮缩放、单击左/右半区缩放与放大后拖拽平移；多图可左右切换 */
export function ImageLightbox({ images, index, onIndexChange, onClose }: ImageLightboxProps) {
  const { t } = useTranslation()
  const imgRef = useRef<HTMLImageElement>(null)
  const [view, setView] = useState({ scale: MIN_SCALE, x: 0, y: 0 })
  // 原生事件与指针回调需要读取最新视图状态，用 ref 镜像避免闭包过期
  const viewRef = useRef(view)
  viewRef.current = view
  const dragRef = useRef<{
    pointerId: number
    startX: number
    startY: number
    originX: number
    originY: number
  } | null>(null)
  const [dragging, setDragging] = useState(false)
  const [zoomSide, setZoomSide] = useState<ZoomSide | null>(null)

  const open = index !== null && index >= 0 && index < images.length
  const current = open ? images[index] : null
  const multiple = images.length > 1

  /** 以 (clientX, clientY) 为锚点缩放，保持锚点处的图像内容不动 */
  const zoomAt = (clientX: number, clientY: number, factor: number) => {
    const img = imgRef.current
    if (!img) return
    const next = computeZoomAt(viewRef.current, img.getBoundingClientRect(), clientX, clientY, factor)
    if (next === viewRef.current) return
    viewRef.current = next
    setView(next)
  }

  const resetView = () => {
    const next = { scale: MIN_SCALE, x: 0, y: 0 }
    viewRef.current = next
    setView(next)
    dragRef.current = null
    setDragging(false)
  }

  // 切换图片或关闭时重置缩放，缩放状态不跨图片保留
  useEffect(() => {
    resetView()
    // resetView 只操作 ref 与 setState，无需进入依赖
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [index])

  // 滚轮缩放：React 的 onWheel 走被动监听无法 preventDefault，需绑定原生非 passive 监听
  useEffect(() => {
    const img = imgRef.current
    if (!img || !open) return
    const handleWheel = (e: WheelEvent) => {
      e.preventDefault()
      zoomAt(e.clientX, e.clientY, e.deltaY < 0 ? WHEEL_ZOOM_FACTOR : 1 / WHEEL_ZOOM_FACTOR)
    }
    img.addEventListener('wheel', handleWheel, { passive: false })
    return () => img.removeEventListener('wheel', handleWheel)
    // zoomAt 内部读取 viewRef/imgRef，始终拿到最新值
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open])

  /** 点击缩放：围绕图片中心缩放并清零平移，保证图片始终屏幕居中 */
  const zoomCentered = (factor: number) => {
    const next = computeCenteredZoom(viewRef.current, factor)
    if (next === viewRef.current) return
    viewRef.current = next
    setView(next)
  }

  /** 按点击位置相对图片垂直中线执行缩小（左半区）/ 放大（右半区） */
  const handleZoomClick = (clientX: number) => {
    const img = imgRef.current
    if (!img) return
    const rect = img.getBoundingClientRect()
    const inLeftHalf = clientX < rect.left + rect.width / 2
    zoomCentered(inLeftHalf ? 1 / CLICK_ZOOM_FACTOR : CLICK_ZOOM_FACTOR)
  }

  /** 按指针位置更新光标形态（左半区缩小镜 / 右半区放大镜） */
  const updateZoomSide = (clientX: number, rect: RectLike) => {
    const side: ZoomSide = clientX < rect.left + rect.width / 2 ? 'out' : 'in'
    setZoomSide((prev) => (prev === side ? prev : side))
  }

  const handlePointerDown = (e: PointerEvent<HTMLImageElement>) => {
    if (viewRef.current.scale <= MIN_SCALE) return
    e.preventDefault()
    e.currentTarget.setPointerCapture(e.pointerId)
    dragRef.current = {
      pointerId: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      originX: viewRef.current.x,
      originY: viewRef.current.y,
    }
    setDragging(true)
  }

  const handlePointerMove = (e: PointerEvent<HTMLImageElement>) => {
    const rect = e.currentTarget.getBoundingClientRect()
    updateZoomSide(e.clientX, rect)
    const drag = dragRef.current
    if (!drag || drag.pointerId !== e.pointerId) return
    const dx = e.clientX - drag.startX
    const dy = e.clientY - drag.startY
    // 位移未超过阈值：仍可能是点击，不更新平移
    if (!isDragMove(dx, dy, CLICK_MOVE_THRESHOLD)) return
    // 按视口夹取平移：图片边缘最多与视口边缘对齐，不允许拖出视口
    const next = clampPan(
      { scale: viewRef.current.scale, x: drag.originX + dx, y: drag.originY + dy },
      rect,
      window.innerWidth,
      window.innerHeight
    )
    viewRef.current = next
    setView(next)
  }

  const handlePointerUp = (e: PointerEvent<HTMLImageElement>) => {
    const drag = dragRef.current
    if (drag && drag.pointerId === e.pointerId) {
      dragRef.current = null
      setDragging(false)
      // 有明显拖拽位移则只结束平移，不响应点击缩放
      if (isDragMove(e.clientX - drag.startX, e.clientY - drag.startY, CLICK_MOVE_THRESHOLD)) return
    }
    handleZoomClick(e.clientX)
  }

  const handlePointerCancel = (e: PointerEvent<HTMLImageElement>) => {
    if (dragRef.current?.pointerId !== e.pointerId) return
    dragRef.current = null
    setDragging(false)
  }

  const step = (delta: number) => {
    if (index === null || images.length === 0) return
    onIndexChange((index + delta + images.length) % images.length)
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) onClose()
      }}
    >
      <DialogContent
        aria-describedby={undefined}
        className="w-fit max-w-none border-0 bg-transparent p-0 shadow-none sm:p-0"
        onKeyDown={(e) => {
          if (e.key === 'ArrowLeft') {
            e.preventDefault()
            step(-1)
          } else if (e.key === 'ArrowRight') {
            e.preventDefault()
            step(1)
          }
        }}
      >
        <DialogTitle className="sr-only">{current?.alt ?? t('playground.imagePreview')}</DialogTitle>
        {current && index !== null && (
          <div className="relative">
            <img
              ref={imgRef}
              src={current.src}
              alt={current.alt}
              draggable={false}
              onPointerDown={handlePointerDown}
              onPointerOver={(e) => updateZoomSide(e.clientX, e.currentTarget.getBoundingClientRect())}
              onPointerMove={handlePointerMove}
              onPointerUp={handlePointerUp}
              onPointerCancel={handlePointerCancel}
              onPointerLeave={() => setZoomSide(null)}
              style={{ transform: `translate(${view.x}px, ${view.y}px) scale(${view.scale})` }}
              className={`max-h-[85vh] max-w-[86vw] touch-none select-none rounded-lg object-contain ${
                dragging ? 'cursor-grabbing' : zoomSide === 'out' ? 'cursor-zoom-out' : 'cursor-zoom-in'
              }`}
            />
            {multiple && (
              <>
                {/* 定位层与视口等大、与弹窗同心（DialogContent 恒在视口中心），
                    左右按钮位置因此只与视口相关，不随图片尺寸变化；
                    fixed 在此不可用：DialogContent 的 translate 会成为 fixed 子元素的定位容器 */}
                <div className="pointer-events-none absolute left-1/2 top-1/2 h-screen w-screen -translate-x-1/2 -translate-y-1/2">
                  <button
                    type="button"
                    onClick={() => step(-1)}
                    title={t('playground.imagePrev')}
                    aria-label={t('playground.imagePrev')}
                    className="pointer-events-auto absolute left-[12vw] top-1/2 grid size-9 -translate-y-1/2 place-items-center rounded-full bg-black/45 text-white backdrop-blur-sm transition-colors hover:bg-black/65 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-white/80"
                  >
                    <ChevronLeft className="size-5" aria-hidden="true" />
                  </button>
                  <button
                    type="button"
                    onClick={() => step(1)}
                    title={t('playground.imageNext')}
                    aria-label={t('playground.imageNext')}
                    className="pointer-events-auto absolute right-[12vw] top-1/2 grid size-9 -translate-y-1/2 place-items-center rounded-full bg-black/45 text-white backdrop-blur-sm transition-colors hover:bg-black/65 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-white/80"
                  >
                    <ChevronRight className="size-5" aria-hidden="true" />
                  </button>
                </div>
                <div className="absolute bottom-2 left-1/2 -translate-x-1/2 rounded-full bg-black/45 px-2.5 py-0.5 text-[12px] font-medium text-white backdrop-blur-sm">
                  {index + 1} / {images.length}
                </div>
              </>
            )}
          </div>
        )}
      </DialogContent>
    </Dialog>
  )
}
