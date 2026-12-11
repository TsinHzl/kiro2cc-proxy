// Copyright (c) 2026 Harllan He. Licensed under MIT.
import { clsx, type ClassValue } from 'clsx'
import { twMerge } from 'tailwind-merge'

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs))
}

export function getModelTone(model: string): { text: string; pip: string } {
  const lower = model.toLowerCase()
  if (lower.includes('opus')) return { text: 'text-brand', pip: 'bg-brand' }
  if (lower.includes('sonnet')) return { text: 'text-ok', pip: 'bg-ok' }
  if (lower.includes('haiku')) return { text: 'text-warn', pip: 'bg-warn' }
  return { text: 'text-ink-2', pip: 'bg-ink-3' }
}
