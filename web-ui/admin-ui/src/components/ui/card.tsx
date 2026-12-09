import * as React from 'react'
import { cn } from '@/lib/utils'

const Card = React.forwardRef<
  HTMLDivElement,
  React.HTMLAttributes<HTMLDivElement>
>(({ className, ...props }, ref) => (
  <div
    ref={ref}
    className={cn(
      // 设计稿 .panel：11px 圆角（rounded-lg = var(--radius)）+ 画布渐变底 + hairline 边 + shadow-md
      // 与已验收的 account-table.tsx（同为 .panel 角色）保持同一档阴影；指标卡那档才是 shadow-hair
      'rounded-lg border border-transparent bg-chat-canvas text-ink shadow-panel',
      className
    )}
    {...props}
  />
))
Card.displayName = 'Card'

const CardContent = React.forwardRef<
  HTMLDivElement,
  React.HTMLAttributes<HTMLDivElement>
>(({ className, ...props }, ref) => (
  <div ref={ref} className={cn('p-6 pt-0', className)} {...props} />
))
CardContent.displayName = 'CardContent'

export { Card, CardContent }
