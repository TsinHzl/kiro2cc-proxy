// Copyright (c) 2026 Harllan He. Licensed under MIT.

/** 卡片头部：全大写小标题 + 装饰图标（余额弹窗各区块共用） */
export function CardHeader({ label, icon }: { label: string; icon: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between text-[11px] font-semibold uppercase tracking-wider text-ink-3">
      <span>{label}</span>
      <span className="opacity-60">{icon}</span>
    </div>
  )
}