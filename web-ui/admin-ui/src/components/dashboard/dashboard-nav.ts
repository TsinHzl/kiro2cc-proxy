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
 * 组装「主要」分组菜单：当且仅当 codexEnabled 开启时在「对话」（chat）之后追加「生图」项。
 * 其余菜单项与顺序保持不变。
 */
export function buildMainNavItems<Icon>(cfg: MainNavLabels<Icon>): MainNavItem<Icon>[] {
  const base: MainNavItem<Icon>[] = [cfg.credentials, cfg.apiKeys, cfg.daily, cfg.models, cfg.chat]
  if (!cfg.codexEnabled) return base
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
