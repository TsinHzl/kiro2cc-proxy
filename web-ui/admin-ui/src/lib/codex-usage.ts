import type { CodexStats, CodexTotals, CodexUsage, OfficialDay, OfficialHistory } from '@/types/codex'

export function splitTotals(rows: OfficialDay[], key: 'clients' | 'models' | 'modelTurns') {
  const totals = new Map<string, number>()
  for (const day of rows) {
    for (const [name, value] of Object.entries(day[key])) {
      totals.set(name, (totals.get(name) ?? 0) + value)
    }
  }
  return [...totals].sort((a, b) => b[1] - a[1])
}

export function cycleEstimate(history: OfficialHistory, usage: CodexUsage, now: number) {
  const reset = Date.parse(usage.reset7dAt ?? '')
  const percent = usage.percent7d
  const start = reset - 7 * 86400000
  if (!(reset > now && start <= now) || percent == null || percent <= 0.5 || percent > 100) return null
  const first = new Date(start).toISOString().slice(0, 10)
  if (history.start > first || history.end !== new Date(now).toISOString().slice(0, 10)) return null
  const days = history.rows.filter(d => d.date >= first)
  if (!days.some(d => d.date === history.end)) return null
  const used = days.reduce((sum, d) => sum + d.credits, 0) / history.creditsPerUsd
  return used > 0 ? { used, estimate: used * 100 / percent, uncertain: percent < 10 } : null
}

export type Metric = 'requests' | 'tokens' | 'cost'
export const tokens = (row: CodexTotals) => row.inputTokens + row.outputTokens
export const measure = (row: CodexTotals, metric: Metric) =>
  metric === 'tokens' ? tokens(row) : row[metric]

export function rank<T extends CodexTotals>(rows: T[], metric: Metric) {
  return [...rows].sort((a, b) => measure(b, metric) - measure(a, metric))
}

export function summarize(stats: CodexStats) {
  const days = Object.entries(stats.history)
    .filter(([, row]) => row.requests > 0)
    .map(([date, row]) => ({ date, ...row }))
    .sort((a, b) => a.date.localeCompare(b.date))
  const active = days.length
  return {
    active,
    trend: days.slice(-60),
    peakCost: rank(days, 'cost')[0],
    peakRequests: rank(days, 'requests')[0],
    topModel: rank(stats.models, 'requests')[0],
    avgCost: active ? stats.total.cost / active : null,
    avgRequests: active ? stats.total.requests / active : null,
    avgTokens: active ? tokens(stats.total) / active : null,
  }
}
