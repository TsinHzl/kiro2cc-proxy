// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 侧边栏主分组菜单组装与 Codex 开关变化时的页面回退逻辑（纯函数，供 Dashboard 与 node --test 共用）。

export type DashboardTab =
  | 'credentials'
  | 'apikeys'
  | 'daily'
  | 'settings'
  | 'logs'
  | 'models'
  | 'chat'
  | 'changelog'
  | 'theme'
  | 'docs'
  | 'prompts'
  | 'imagegen'

export interface MainNavItem<Icon = unknown> {
  key: string
  label: string
  icon: Icon
  count: number | undefined
  active: boolean
  onClick: () => void
}

export interface MainNavLabels<Icon = unknown> {
  credentials: MainNavItem<Icon>
  apiKeys: MainNavItem<Icon>
  daily: MainNavItem<Icon>
  models: MainNavItem<Icon>
  chat: MainNavItem<Icon>
  imageGenLabel: string
  imageGenIcon: Icon
  codexEnabled: boolean
  activeTab: DashboardTab
  onSelectImageGen: () => void
}

/**
 * 组装「主要」分组菜单：仅在 codexEnabled 开启时将「图片生成」放在「对话」之前。
 * 其余菜单项与顺序保持不变。
 */
export function buildMainNavItems<Icon>(cfg: MainNavLabels<Icon>): MainNavItem<Icon>[] {
  const base: MainNavItem<Icon>[] = [cfg.credentials, cfg.apiKeys, cfg.daily, cfg.models]
  if (!cfg.codexEnabled) return [...base, cfg.chat]
  return [
    ...base,
    {
      key: 'imagegen',
      label: cfg.imageGenLabel,
      icon: cfg.imageGenIcon,
      count: undefined,
      active: cfg.activeTab === 'imagegen',
      onClick: cfg.onSelectImageGen,
    },
    cfg.chat,
  ]
}

/** codexEnabled 变为关闭时，若当前停在生图页则回退到账号管理页；其它页保持不变。 */
export function resolveDashboardTabAfterCodexToggle(
  activeTab: DashboardTab,
  codexOn: boolean
): DashboardTab {
  if (!codexOn && activeTab === 'imagegen') return 'credentials'
  return activeTab
}
