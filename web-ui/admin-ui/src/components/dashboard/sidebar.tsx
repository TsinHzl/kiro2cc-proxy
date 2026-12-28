// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 侧边栏区块（自 dashboard.tsx 拆出，纯代码搬移）
import { useEffect, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Languages, LogOut, Server, PanelLeft, Sun, Moon } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'
import { SIDEBAR_LABEL_HIDE, SIDEBAR_LABEL_SHOW, SIDEBAR_MOTION_BASE } from '@/components/dashboard/panel-constants'
import { LANG_STORAGE_KEY } from '@/i18n'
import { useLatestGitHubVersion, isNewerVersion } from '@/hooks/use-credentials'
import { GITHUB_REPO_URL } from '@/lib/constants'

// lucide-react 的 Github 品牌图标已标记 @deprecated（v1.0 移除），改用内联 SVG（路径取自 simple-icons）
function GitHubIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" className={className}>
      <path d="M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12" />
    </svg>
  )
}

/**
 * 保持 Tooltip 与触发按钮在展开/收起切换期间始终挂载，避免父级包裹树变更导致
 * <button> 被卸载重建而打断 CSS 过渡；展开态恒定关闭，不触发浮层或 aria-describedby。
 */
function SidebarNavTooltip({
  collapsed,
  fullLabel,
  children,
}: {
  collapsed: boolean
  fullLabel: string
  children: ReactNode
}) {
  const [open, setOpen] = useState(false)

  useEffect(() => {
    if (!collapsed) setOpen(false)
  }, [collapsed])

  return (
    <Tooltip open={collapsed ? open : false} onOpenChange={(next) => setOpen(collapsed && next)}>
      <TooltipTrigger asChild>{children}</TooltipTrigger>
      {collapsed && <TooltipContent side="right">{fullLabel}</TooltipContent>}
    </Tooltip>
  )
}

export interface NavItem {
  key: string
  label: string
  icon: typeof Server
  count: number | undefined
  active: boolean
  onClick: () => void
}

interface SidebarProps {
  sidebarCollapsed: boolean
  isDesktop: boolean
  navGroups: { title: string; items: NavItem[] }[]
  serverInfo: { version: string } | undefined
  serverInfoError: boolean
  theme: string
  toggleSidebarCollapsed: () => void
  handleLogout: () => void
  toggleTheme: (x: number, y: number) => void
  mobileOpen?: boolean
  onMobileClose?: () => void
}

export function Sidebar({
  sidebarCollapsed,
  isDesktop,
  navGroups,
  serverInfo,
  serverInfoError,
  theme,
  toggleSidebarCollapsed,
  handleLogout,
  toggleTheme,
  mobileOpen = false,
  onMobileClose,
}: SidebarProps) {
  const { t, i18n } = useTranslation()
  // 移动端（<768px）抽屉始终保持展开态内部排版，避免滑入过程中同步触发布局折返动画
  const collapsed = sidebarCollapsed && isDesktop && !mobileOpen
  const language = i18n.language === 'en' ? 'en' : 'zh'
  const nextLanguage = language === 'en' ? 'zh' : 'en'
  const nextLanguageLabel = nextLanguage === 'en'
    ? t('settings.languageEn')
    : t('settings.languageZh')

  const toggleLanguage = () => {
    i18n.changeLanguage(nextLanguage)
    localStorage.setItem(LANG_STORAGE_KEY, nextLanguage)
  }

  // 页脚状态点：加载中 / 请求失败时 serverInfo 为 undefined；已有缓存后端再断开则由 isError 兜底转灰
  const serverHealthy = !!serverInfo?.version && !serverInfoError
  const serverStatusLabel = serverHealthy
    ? `kiro2cc-proxy v${serverInfo.version} · ${t('dashboard.serviceRunning')}`
    : t('dashboard.serviceUnknown')

  // 更新徽章：本地版本低于 GitHub 最新 release 时提示（查询失败静默不展示）
  const { data: latestVersion } = useLatestGitHubVersion()
  const hasUpdate = !!serverInfo?.version && !!latestVersion && isNewerVersion(latestVersion, serverInfo.version)
  const footerIconWrap = `absolute top-3 h-7 w-7 transition-[right,transform] ${SIDEBAR_MOTION_BASE}`

  return (
    <>
      <div
        className={`fixed inset-0 z-30 bg-black/45 backdrop-blur-[1px] transition-[opacity,visibility] ${SIDEBAR_MOTION_BASE} md:hidden ${
          mobileOpen ? 'visible opacity-100' : 'pointer-events-none invisible opacity-0'
        }`}
        onClick={onMobileClose}
        aria-hidden="true"
      />
      <aside
        id="admin-sidebar"
        className={`${sidebarCollapsed ? 'w-16' : 'w-[208px]'} max-md:w-[208px] max-md:z-40 ${mobileOpen ? 'max-md:visible max-md:translate-x-0' : 'max-md:invisible max-md:-translate-x-full'} bg-sidebar-canvas bg-grid-dot border-r-[0.5px] border-hairline fixed top-0 left-0 bottom-0 z-10 flex flex-col overflow-hidden transition-[width,transform,visibility] ${SIDEBAR_MOTION_BASE}`}
      >
        <div
          className={`relative shrink-0 overflow-hidden border-b-[0.5px] border-hairline transition-[height] ${SIDEBAR_MOTION_BASE} ${
            collapsed ? 'h-[90.5px]' : 'h-[64.5px]'
          }`}
        >
          <div className="group">
            {/* 方案 4（Aurora Prism）图标自带圆角底座与极光边框，故不再套品牌渐变方块；
                随主题切换 dark / light 两版，与设计稿 preview.html 的实机模拟一致 */}
            {/* 必须走 BASE_URL 拼接：vite 的 base('/admin/') 只重写 index.html 的
                href/src，不改 TS 源码字符串，写死 "/logo-*.svg" 会打到根路径 404 */}
            {/* logo 与标题各自独立成链：版本号链接不能嵌套在 anchor 内（HTML 不允许嵌套锚点） */}
            <a
              href={GITHUB_REPO_URL}
              target="_blank"
              rel="noopener noreferrer"
              className={`absolute top-3 flex h-[30px] w-[30px] items-center transition-[left,transform] ${SIDEBAR_MOTION_BASE} ${
                collapsed ? 'left-[16.5px] translate-y-0' : 'left-4 translate-y-[6px]'
              }`}
            >
              <img
                src={`${import.meta.env.BASE_URL}logo-aurora-dark.svg`}
                alt="Kiro2CCProxy"
                className="hidden h-[30px] w-[30px] shrink-0 rounded-[7px] shadow-hair dark:block"
              />
              <img
                src={`${import.meta.env.BASE_URL}logo-aurora-light.svg`}
                alt="Kiro2CCProxy"
                className="h-[30px] w-[30px] shrink-0 rounded-[7px] shadow-hair dark:hidden"
              />
            </a>
            <div
              aria-hidden={collapsed}
              className={`absolute left-[56px] top-0 flex h-[64px] w-[98px] flex-col justify-center pt-[2px] transition-[opacity,transform] motion-reduce:transition-none ${
                collapsed ? SIDEBAR_LABEL_HIDE : SIDEBAR_LABEL_SHOW
              }`}
            >
              <a
                href={GITHUB_REPO_URL}
                target="_blank"
                rel="noopener noreferrer"
                tabIndex={collapsed ? -1 : undefined}
                className="block whitespace-nowrap text-[13.5px] font-semibold leading-[1.2] tracking-[-.01em] transition-colors group-hover:text-brand"
              >
                Kiro2CCProxy
              </a>
              {/* 副标题行：运行状态点 + 版本号（自原页脚上移），版本号保留外链 */}
              <div className="mt-0.5 flex items-center gap-1.5">
                <span
                  role="img"
                  aria-label={serverStatusLabel}
                  title={serverStatusLabel}
                  className={`h-1.5 w-1.5 shrink-0 rounded-full ring-[3px] ${serverHealthy ? 'bg-ok ring-ok-soft' : 'bg-ink-3 ring-surface-3'}`}
                />
                {/* 加载中 / 请求失败时隐藏版本号只留灰点，避免展示无效版本 */}
                {serverHealthy && (
                  <a
                    href={GITHUB_REPO_URL}
                    target="_blank"
                    rel="noopener noreferrer"
                    tabIndex={collapsed ? -1 : undefined}
                    className="truncate text-[10.5px] text-ink-3 transition-colors hover:text-brand"
                  >
                    v{serverInfo.version}
                    {hasUpdate && (
                      <span
                        className="ml-1 inline-block rounded-full bg-orange-50 px-1 text-[10px] font-semibold leading-normal text-orange-700 ring-[0.5px] ring-inset ring-orange-400 dark:bg-orange-950 dark:text-orange-300 dark:ring-orange-500"
                        title={t('dashboard.updateAvailable')}
                        aria-label={t('dashboard.updateAvailable')}
                      >
                        {t('dashboard.updateBadge')}
                      </span>
                    )}
                  </a>
                )}
              </div>
            </div>
          </div>
          {/* 外层只承担 right 过渡动画；折叠态下它的静态 hitbox 仍停在 top 19px，
              会盖住上方 logo 链接（内层 translate-y 只是视觉位移），故禁用其指针事件，
              由内层恢复 —— 折叠按钮本身仍可点击 */}
          <div
            className={`pointer-events-none absolute top-[19px] h-7 w-7 transition-[right] ease-[cubic-bezier(0.22,1,0.36,1)] motion-reduce:transition-none ${
              collapsed ? 'right-[17.5px] delay-[50ms] duration-[280ms]' : 'right-4 delay-0 duration-[240ms]'
            }`}
          >
            <div
              className={`pointer-events-auto h-7 w-7 transition-transform ease-[cubic-bezier(0.22,1,0.36,1)] motion-reduce:transition-none ${
                collapsed ? 'translate-y-[31px] delay-0 duration-[200ms]' : 'translate-y-0 delay-[40ms] duration-[240ms]'
              }`}
            >
              <Button
                variant="ghost"
                size="icon"
                className="h-7 w-7 shrink-0 text-ink-3 hover:bg-surface-3 hover:text-ink-2"
                onClick={() => (mobileOpen && onMobileClose ? onMobileClose() : toggleSidebarCollapsed())}
                title={collapsed ? t('dashboard.expandSidebar') : t('dashboard.collapseSidebar')}
                aria-label={collapsed ? t('dashboard.expandSidebar') : t('dashboard.collapseSidebar')}
              >
                <PanelLeft className="h-3.5 w-3.5" />
              </Button>
            </div>
          </div>
        </div>
        <nav className="flex-1 overflow-y-auto overflow-x-hidden px-2 py-3">
          <TooltipProvider delayDuration={200}>
            {navGroups.map((group, groupIndex) => (
              <div key={group.title}>
                {groupIndex === 0 ? (
                  <div
                    aria-hidden={collapsed}
                    className={`grid transition-[grid-template-rows,opacity] ${SIDEBAR_MOTION_BASE} ${
                      collapsed ? 'grid-rows-[0fr] opacity-0' : 'grid-rows-[1fr] opacity-100'
                    }`}
                  >
                    <div className="min-h-0 overflow-hidden">
                      <div className="whitespace-nowrap px-2.5 pb-1.5 pt-0.5 text-[10px] font-semibold uppercase tracking-[.09em] text-ink-3">
                        {group.title}
                      </div>
                    </div>
                  </div>
                ) : (
                  <div>
                    <div
                      aria-hidden={collapsed}
                      className={`grid transition-[grid-template-rows,opacity] ${SIDEBAR_MOTION_BASE} ${
                        collapsed ? 'grid-rows-[0fr] opacity-0' : 'grid-rows-[1fr] opacity-100'
                      }`}
                    >
                      <div className="min-h-0 overflow-hidden">
                        <div className="whitespace-nowrap px-2.5 pb-1.5 pt-3 text-[10px] font-semibold uppercase tracking-[.09em] text-ink-3">
                          {group.title}
                        </div>
                      </div>
                    </div>
                    <div
                      aria-hidden={!collapsed}
                      className={`grid transition-[grid-template-rows,opacity] ${SIDEBAR_MOTION_BASE} ${
                        collapsed ? 'grid-rows-[1fr] opacity-100' : 'grid-rows-[0fr] opacity-0'
                      }`}
                    >
                      <div className="min-h-0 overflow-hidden">
                        {/* 设计稿 .shell.is-collapsed .nav-group：标题降级为 0.5px 分隔线，首组不渲染 */}
                        <div
                          role={collapsed ? 'separator' : undefined}
                          aria-label={collapsed ? group.title : undefined}
                          className={`mx-[14px] my-[9px] h-[0.5px] bg-hairline-2 transition-transform ${SIDEBAR_MOTION_BASE} ${
                            collapsed ? 'scale-x-100' : 'scale-x-50'
                          }`}
                        />
                      </div>
                    </div>
                  </div>
                )}
                {group.items.map(({ key, label, icon: Icon, count, active, onClick }) => {
                  // tooltip 与 aria-label 同源：收起态文案 / 计数被隐藏，可访问名称仍完整
                  const fullLabel = count === undefined ? label : `${label} · ${count}`
                  return (
                    <SidebarNavTooltip key={key} collapsed={collapsed} fullLabel={fullLabel}>
                      <button
                        onClick={() => {
                          onClick()
                          onMobileClose?.()
                        }}
                        aria-label={fullLabel}
                        aria-current={active ? 'true' : undefined}
                        className={`mb-0.5 flex h-[34px] w-full items-center overflow-hidden rounded-[8px] text-[12.5px] [transition:padding_280ms_cubic-bezier(0.22,1,0.36,1),gap_280ms_cubic-bezier(0.22,1,0.36,1),background-color_150ms_ease,color_150ms_ease,box-shadow_150ms_ease] motion-reduce:transition-none ${
                          collapsed ? 'gap-0 pl-[15.5px] pr-0' : 'gap-[9px] px-2.5'
                        } ${
                          active
                            ? 'bg-brand-soft font-semibold text-brand shadow-[inset_0_0_0_0.5px_var(--brand-line)]'
                            : 'font-[450] text-ink-2 hover:bg-surface-3/80 hover:text-ink'
                        }`}
                      >
                        <Icon className="h-4 w-4 shrink-0" />
                        <span
                          aria-hidden={collapsed}
                          className={`flex min-w-[145px] flex-1 items-center gap-2 transition-[opacity,transform] motion-reduce:transition-none ${
                            collapsed ? SIDEBAR_LABEL_HIDE : SIDEBAR_LABEL_SHOW
                          }`}
                        >
                          <span className="truncate">{label}</span>
                          {count !== undefined && (
                            <span className={`ml-auto shrink-0 rounded-full px-1.5 py-px font-mono text-[10px] font-semibold tabular-nums ${active ? 'bg-surface/75 text-brand' : 'bg-surface-3/80 text-ink-3'}`}>{count}</span>
                          )}
                        </span>
                      </button>
                    </SidebarNavTooltip>
                  )
                })}
              </div>
            ))}
          </TooltipProvider>
        </nav>
        {/* 语言区：替换身份信息，主题切换仍独立保留 */}
        <div
          className={`relative shrink-0 overflow-hidden border-t-[0.5px] border-hairline transition-[height] ${SIDEBAR_MOTION_BASE} ${
            collapsed ? 'h-[163.5px]' : 'h-[52.5px]'
          }`}
        >
          <div
            className={`absolute top-2.5 transition-[left] ${SIDEBAR_MOTION_BASE} ${
              collapsed ? 'left-[15.5px]' : 'left-3'
            }`}
          >
            <Button
              variant="ghost"
              className={`h-8 shrink-0 justify-start gap-0 text-ink-2 hover:bg-brand-soft hover:text-brand transition-[padding,background-color,color,transform] ${SIDEBAR_MOTION_BASE} ${
                collapsed ? 'px-[7.5px]' : 'px-2'
              }`}
              onClick={toggleLanguage}
              title={t('dashboard.switchLanguageTo', { language: nextLanguageLabel })}
              aria-label={t('dashboard.switchLanguageTo', { language: nextLanguageLabel })}
            >
              <Languages className="h-3.5 w-3.5 shrink-0" />
              <span
                aria-hidden={collapsed}
                className={`grid transition-[grid-template-columns,margin,opacity] motion-reduce:transition-none ${
                  collapsed
                    ? 'ml-0 grid-cols-[0fr] opacity-0 duration-150 ease-out'
                    : 'ml-2 grid-cols-[1fr] opacity-100 delay-75 duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]'
                }`}
              >
                <span className="flex min-w-0 items-center overflow-hidden">
                  <span className="whitespace-nowrap rounded-[5px] bg-surface-3 px-1.5 py-0.5 text-[10px] font-semibold text-ink-3">
                    {language === 'en' ? 'EN' : '中'}
                  </span>
                </span>
              </span>
            </Button>
          </div>
          <div className={`${footerIconWrap} ${collapsed ? 'right-[17.5px] translate-y-[39px]' : 'right-[86px] translate-y-0'}`}>
            <Button
              variant="ghost"
              size="icon"
              asChild
              className="h-7 w-7 shrink-0 text-ink-3 hover:bg-surface-3 hover:text-ink-2"
            >
              <a
                href={GITHUB_REPO_URL}
                target="_blank"
                rel="noopener noreferrer"
                title={t('dashboard.openGitHub')}
                aria-label={t('dashboard.openGitHub')}
              >
                <GitHubIcon className="h-3.5 w-3.5" />
              </a>
            </Button>
          </div>
          <div className={`${footerIconWrap} ${collapsed ? 'right-[17.5px] translate-y-[76px]' : 'right-[49px] translate-y-0'}`}>
            <Button
              variant="ghost"
              size="icon"
              className="h-7 w-7 shrink-0 text-ink-3 hover:bg-surface-3 hover:text-ink-2"
              onClick={(e) => toggleTheme(e.clientX, e.clientY)}
              title={theme === 'dark' ? t('dashboard.toggleLightMode') : t('dashboard.toggleDarkMode')}
              aria-label={theme === 'dark' ? t('dashboard.toggleLightMode') : t('dashboard.toggleDarkMode')}
            >
              {theme === 'dark' ? <Sun className="h-3.5 w-3.5" /> : <Moon className="h-3.5 w-3.5" />}
            </Button>
          </div>
          <div className={`${footerIconWrap} ${collapsed ? 'right-[17.5px] translate-y-[113px]' : 'right-3 translate-y-0'}`}>
            <Button
              variant="ghost"
              size="icon"
              className="h-7 w-7 shrink-0 text-ink-3 hover:bg-danger-soft hover:text-danger"
              onClick={handleLogout}
              title={t('common.logout')}
              aria-label={t('common.logout')}
            >
              <LogOut className="h-3.5 w-3.5" />
            </Button>
          </div>
        </div>
      </aside>
    </>
  )
}
