import { useState } from 'react'
import type { CodexAccount } from '@/types/codex'

type Snapshot<T> = {
  id: number
  createdAt: string
  date: string
  days: number
  data: T
}

// 等待或失败时只能沿用同一账号、同一统计日的结果，天数也必须与数据一起保留。
export function selectUsageSnapshot<T>(
  previous: Snapshot<T> | undefined,
  { id, createdAt }: Pick<CodexAccount, 'id' | 'createdAt'>,
  date: string,
  days: number,
  data: T | undefined,
) {
  const same = previous?.id === id && previous.createdAt === createdAt && previous.date === date
  if (data === undefined) return same ? previous : undefined
  if (same && previous.days === days && previous.data === data) return previous
  return { id, createdAt, date, days, data }
}

export function useUsageSnapshot<T>(account: CodexAccount, date: string, days: number, data: T | undefined) {
  const [previous, setPrevious] = useState<Snapshot<T>>()
  const shown = selectUsageSnapshot(previous, account, date, days, data)
  if (shown !== previous) setPrevious(shown)
  return shown
}
