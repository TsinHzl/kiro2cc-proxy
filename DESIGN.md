# DESIGN.md — 网页端 UI 约束

本文件约束 `web-ui/admin-ui` 与 `web-ui/user-ui` 的全部前端改动（含 AI 生成的代码）。
可机检部分由 CI 强制：`pnpm test`（`scripts/*.test.mjs`）与 `pnpm check:contrast`（WCAG AA 审计）。

## 1. 设计令牌：双轨制

`index.css` 的 `:root` / `.dark` 同时维护两套令牌，改色时两处必须同步（行尾有 ↔ 配对注释）：

| shadcn 轨（HSL 三元组） | 原生轨（hex/rgba） | 语义 |
|---|---|---|
| `--background` | `--bg` #F6F7F8 | 页面底 |
| `--card` / `--popover` | `--surface` #FFFFFF | 卡片 / 弹层 |
| `--secondary` / `--muted` / `--accent` | `--surface-3` | 次级表面（`--accent` 是 hover 表面，非强调色） |
| `--foreground` | `--ink` | 主文字 |
| `--muted-foreground` | `--ink-2` / `--ink-3` | 次 / 弱文字 |
| `--border` / `--input` | `--hairline` / `--hairline-2` | 分隔线 |
| `--primary` / `--ring` | `--brand` | 品牌色（填充） |
| `--destructive` | `--danger` | 危险色 |

硬规则：

- 品牌色一律命名 `--brand{,-hover,-deep,-soft,-line,-fg,-ink}`，绝不复用 `--accent`（与 shadcn 语义冲突）。
- 文字用 `text-brand`（走 `--brand-ink`，对比度达标）；`bg-brand` 仅用于填充。
- 原生轨令牌是整值 `var()`，**不能加透明度修饰**：`bg-brand/50` 会静默生成空规则。半透明一律用 `-soft` / `-line` 变体。
- 语义色成组存在：`--ok{,-soft,-line}` / `--warn{,-soft,-line}` / `--danger{,-soft,-line}` / `--enable`。
- 主题类只允许挂在 `<html>`（`:root.theme-<id>`），不支持局部容器套用。

## 2. 主题体系

- admin-ui：**36 个色彩主题 × 明暗 = 72 变体**。CSS 在 `src/themes.css`，展示元数据在 `src/theme-definitions.ts`，两者必须一一对应。
- 选择器固定 `:root.theme-<id>` / `:root.dark.theme-<id>`；`theme-default` 为空占位，沿用基准令牌。
- 出厂默认：浅色 + `spotify` + 画布渐变开启。`use-theme.ts` 的三个默认常量必须与 `index.html` 内联引导脚本一致。
- 持久化 key：`admin-ui-theme-mode` / `admin-ui-color-theme` / `admin-ui-canvas-gradient`（旧 `admin-ui-theme` 自动迁移）；user-ui 独立使用 `user-ui-theme`，默认暗色。
- 防闪烁：`index.html` 内联脚本必须在 React 挂载前完成 `dark` / `theme-<id>` / `canvas-gradient` 三个 class 的写入。
- 明暗切换走 View Transitions 圆形扩散（550ms，`cubic-bezier(0.22,1,0.36,1)`）；不支持该 API 或 `prefers-reduced-motion: reduce` 时直接切换，不做降级动画。
- 新增主题：同时改 `themes.css`（明暗两组）、`theme-definitions.ts`（联合类型 + 数组），并跑 `pnpm check:contrast`。

## 3. 样式表达

- **Tailwind 原子类优先**。`index.css` 的 `@layer components` 白名单仅三类，新增第 4 类须先在本文档说明为何原子类无法表达：
  1. `.logstream` / `.logrow` / `.lv` —— 等宽日志行，需后代选择器与 `content-visibility`
  2. `.plot-grid` / `.plot-y` / `.plot-band` / `.plot-x` —— 图表百分比定位层
  3. `.tl-main` / `.rel` —— 时间线竖线伪元素
- **全站去边框**：可见边框一律 `border-transparent`（保留布局宽度），靠背景层次与阴影分隔。保留项仅两处：表格行分隔线、复选框边框。
- **可见线统一 0.5px**：`border-[0.5px]` 或 `inset 0 0 0 0.5px`。
- 语义画布类必用，不得手写背景色：`bg-app-canvas`（页面底）、`bg-sidebar-canvas`（侧栏/移动顶栏）、`bg-sticky-canvas`（吸顶页头）、`bg-chat-canvas`（面板）、`bg-composer-canvas`（输入浮层）、`bg-glass-pop`（弹层）、`bg-grid-dot`（点阵纹理）。
- 圆角：面板 `rounded-lg`（11px，`var(--radius)`）或 `rounded-[12px]`（`table-kit` PANEL）；按钮 8px；徽章/输入 6px 档。
- 阴影三档：`shadow-hair`（指标卡、按钮）→ `shadow-panel`（面板）→ `shadow-pop`（浮层）。不得覆盖 Tailwind 内置 `shadow-sm/md`。
- 数字一律 `tabular-nums`；长文本用 `truncate` + `title`，不换行撑破布局。

## 4. 共享原语：只用共享组件，不手写

| 需求 | 必须使用 | 禁止 |
|---|---|---|
| 按钮 | `ui/button` 的 `Button`（`variant` / `size`；图标按钮 `size="icon"`）；行内图标钮用 `table-kit` 的 `ICON_BTN` | 手写 `<button>` 样式串 |
| 卡片/面板 | `ui/card` 的 `Card` 或 `table-kit` 的 `PANEL` | 自行拼 `rounded + border + shadow` |
| 表格 | `table-kit`：`TableScroll` / `TH_BASE` / `CELL` / `ROW_HOVER` / `Pager` / `DataCheckbox` | 裸 `<table>` 自定行分隔 |
| 页头 | `PageHead`（`crumb` / `title` / `note` / `actions` / `onBack`） | 每页手写面包屑 |
| 指标条/环形图/sparkline/环比 | `components/metrics.tsx`（`MetricsBar` / `Ring` / `Sparkline` / `Delta`） | 页面内联重复实现 |
| 工具条/搜索/分段筛选/更新时间 | `components/toolbar.tsx` | 手写搜索框与筛选按钮组 |
| 操作条按钮 | `panel-constants.ts` 的 `ACTION_BTN` / `ACTION_BTN_PRIMARY` | 仿写同类按钮 |
| 表单 | `ui/input` / `ui/select` / `ui/date-picker` | 裸 `<input>` / `<select>` |
| 对话框/菜单 | `ui/dialog` / `ui/dropdown-menu` / `ui/confirm-dialog`（Radix） | 自建遮罩与焦点管理 |
| 提示 | `lib/toast.ts`（sonner）或 `ui/tooltip` | `alert()` |
| 图标 | `lucide-react`；按钮内 15px、行内 14px | 内联 SVG（品牌图标除外，放 `brand-icons.tsx`） |

新增通用结构时，先在 `components/` 建共享件，再在页面消费，不在页面内首次内联。

## 5. 排版

- 字体：`IBM Plex Sans`（拉丁）+ `PingFang SC` / `Hiragino Sans GB` 兜底中文；等宽用 `IBM Plex Mono`。
- 自托管：`public/fonts/` woff2 + `fonts.css`（`font-display: swap`），由 `index.html` 引入，禁止回退到 CDN。
- 字号只在实际档位内取：`8.5 / 9 / 9.5 / 10 / 10.5 / 11 / 11.5 / 12 / 12.5 / 13 / 13.5 / 17 / 20px`。页面主标题 20px；面板标题 10.5px 大写 + `tracking-[.08em]`；表格与日志主体 11.5~12.5px。
- 行高：正文 1.5~1.55，标题 1.2。标题字距 `tracking-[-.025em]`。

## 6. 动效

- 时长档位：遮罩 200/150ms；居中弹窗 220/150ms；浮层 140/100ms；按钮与 hover 150ms。
- 弹窗进场 `cubic-bezier(0.16,1,0.3,1)`；退场帧必须 `forwards`（Radix 等 `animationend` 再卸载，否则闪回）；居中弹窗关键帧必须重写完整 `translate(-50%,-50%)`。
- 加载态统一 `RefreshCw` + `animate-spin`，不加装饰性或循环动画（`typing-dot` 是唯一例外，用于对话页生成指示）。
- 尊重 `prefers-reduced-motion`。

## 7. 响应式与桌面零回归

- 断点只用 Tailwind 默认档，移动外壳分界在 `md`（768px）：
  - `<768px`：侧栏变全屏抽屉 + 固定顶栏（h-12，主区 `pt-[62px]`），遮罩 `bg-black/45`
  - `>=768px`：侧栏常驻（展开 `208px` / 收起 `64px`），主区 `px-9 py-7`，宽度过渡 280ms（`cubic-bezier(0.22,1,0.36,1)`）
- **硬约束：网页端（>=1024px）的功能、视觉结构、交互入口与行为零回归。** 手机/平板适配只能以断点内覆盖的方式新增，不得改动桌面基线样式；修改共享组件必须核验桌面端。
- 手机端隐藏的入口必须在窄屏有等价路径（例如操作条文字 `hidden sm:inline` 时图标仍带 `aria-label`）。

## 8. 无障碍与对比度

- 每个主题的浅色与深色变体中，文字令牌相对实际背面对比度 **≥ 4.5:1（WCAG AA）**，由 `scripts/theme-contrast.py` 审计、CI `pnpm check:contrast` 强制执行。
- 新增或调整任何色值（含主题底色、`--ink-*`、`--enable`）后必须重跑该脚本。
- 图标按钮必须有 `aria-label`；装饰性 `<svg>` 加 `aria-hidden="true"`。
- 焦点态统一 `focus-visible:ring-1 focus-visible:ring-brand`；禁止移除焦点轮廓而不提供替代。
- 弹层与菜单使用 Radix 原语，保证键盘导航与焦点归还。

## 9. 文案与 i18n

- admin-ui：所有可见文案走 `t('namespace.key')`；新增 key 必须同时写入 `i18n/locales/zh.json` 与 `en.json` 的同一位置；占位符用 `{{name}}`，禁止字符串拼接。
- user-ui：无 i18n 基建，文案直接中文，保持与现有实现一致。
- API 名、库名、协议名词保留原文，不翻译。

## 10. 构建与验证

```bash
cd web-ui/admin-ui && npm run build      # tsc -b && vite build
cd web-ui/admin-ui && pnpm test          # scripts/*.test.mjs（需先 build）
cd web-ui/admin-ui && pnpm check:contrast
cd web-ui/user-ui  && npm run build
```

- CI `test.yaml` 的 `admin-ui` job 强制 build + test + check:contrast；`user-ui` job 仅 build。
- 前端改动必须至少通过 `tsc -b`；视觉改动需在 >=1024px 视口核对桌面无回归。
- `web-ui/*/dist` 为 `rust-embed` 编译期内嵌产物，dist 缺失会导致 release 构建失败。
