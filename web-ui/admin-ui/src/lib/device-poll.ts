// Copyright (c) 2026 Harllan He. Licensed under MIT.

/**
 * 设备码轮询节奏计算（纯函数，便于单测）。
 *
 * 全链路只在 {@link nextDelay} 中叠加一次增量：后端 `slow_down` 只透传标志，
 * 不修改 interval，避免前后端重复叠加导致间隔失控。
 */

/** `slow_down` 时每次叠加的秒数 */
const SLOW_DOWN_STEP_SECS = 5
/** 慢速模式下的最小轮询间隔（秒） */
const MIN_SLOW_DELAY_SECS = 10

/**
 * 下一次轮询应等待的秒数。
 *
 * @param interval 后端返回的原始间隔（秒）
 * @param slowDown 后端透传的 `slow_down` 标志
 */
export function nextDelay(interval: number, slowDown: boolean): number {
  const base = Number.isFinite(interval) && interval > 0 ? interval : 5
  if (!slowDown) return base
  return Math.max(base + SLOW_DOWN_STEP_SECS, MIN_SLOW_DELAY_SECS)
}

/**
 * 是否应停止轮询（到达设备码有效期）。
 *
 * @param nowMs 当前时间戳（毫秒）
 * @param expiresAtMs 会话到期时间戳（毫秒）
 */
export function shouldStop(nowMs: number, expiresAtMs: number): boolean {
  return nowMs >= expiresAtMs
}

/** 后端返回非法剩余秒数时的兜底有效期（秒）：避免 NaN 导致永不到期 */
const FALLBACK_REMAINING_SECS = 600

/**
 * 把后端返回的「剩余秒数字符串」换算为绝对到期时间戳（毫秒）。
 *
 * 非数字 / 0 / 负数 / 非有限值，以及换算后溢出为 Infinity 的超大值，
 * 一律回退到 {@link FALLBACK_REMAINING_SECS}，保证 `shouldStop` 始终有可比较的上界。
 *
 * @param expiresAtRaw 后端返回的剩余秒数（字符串或数字）
 * @param nowMs 当前时间戳（毫秒）
 */
export function resolveExpiresAtMs(expiresAtRaw: string | number, nowMs: number): number {
  const secs = Number(expiresAtRaw)
  const safeSecs = Number.isFinite(secs) && secs > 0 ? secs : FALLBACK_REMAINING_SECS
  const ms = nowMs + safeSecs * 1000
  // 超大有限值（如 1e308）乘以 1000 会溢出为 Infinity，此处兜底
  return Number.isFinite(ms) ? ms : nowMs + FALLBACK_REMAINING_SECS * 1000
}
