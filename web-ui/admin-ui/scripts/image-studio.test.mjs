// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import test from 'node:test'

const models = await import('../src/components/image-studio/image-studio-models.ts')
const templatesLib = await import('../src/components/image-studio/image-studio-templates.ts')
const nav = await import('../src/components/dashboard/dashboard-nav.ts')

const zh = JSON.parse(fs.readFileSync(new URL('../src/i18n/locales/zh.json', import.meta.url), 'utf8'))
const en = JSON.parse(fs.readFileSync(new URL('../src/i18n/locales/en.json', import.meta.url), 'utf8'))

function flattenKeys(obj, prefix = '') {
  const out = []
  for (const [k, v] of Object.entries(obj)) {
    const full = prefix ? `${prefix}.${k}` : k
    if (v !== null && typeof v === 'object' && !Array.isArray(v)) {
      out.push(...flattenKeys(v, full))
    } else {
      out.push(full)
    }
  }
  return out.sort()
}

function makeTemplate(overrides) {
  return {
    id: 1,
    name: '默认模板',
    prompt: '画一只猫',
    model: 'gpt-image-2',
    size: 'auto',
    quality: 'auto',
    outputFormat: 'png',
    background: 'auto',
    style: '',
    tags: [],
    favorite: false,
    usageCount: 0,
    lastUsedAt: null,
    createdAt: 1000,
    updatedAt: 1000,
    ...overrides,
  }
}

function makeJob(overrides) {
  return {
    id: 1,
    status: 'succeeded',
    prompt: '画一只猫',
    mode: 'generate',
    params: {
      prompt: '画一只猫',
      model: 'gpt-image-2-2k',
      size: '2048x2048',
      quality: 'high',
      outputFormat: 'png',
      background: 'opaque',
      style: 'cinematic',
    },
    inputImageCount: 0,
    templateId: null,
    errorMessage: '',
    warning: '',
    durationMs: 5000,
    createdAt: 1000,
    startedAt: 1100,
    completedAt: 6000,
    assets: [],
    ...overrides,
  }
}

test('提示词去除首尾空白后按 Unicode 码点判断 8000 字上限', () => {
  const prompt = 'a'.repeat(7999) + '😀'
  assert.equal(models.imageRequestError({ prompt: ` ${prompt} ` }), null)
  assert.equal(models.imageRequestError({ prompt: `${prompt}字` }), 'promptTooLong')
})

test('图片生成按完整请求的 UTF-8 字节数和风格词码点数校验', () => {
  const request = { prompt: '猫', inputImages: [''] }
  const remaining = 48 * 1024 * 1024 - Buffer.byteLength(JSON.stringify(request))
  request.inputImages = ['A'.repeat(remaining)]
  assert.equal(models.imageRequestError(request), null)
  assert.equal(models.imageRequestError({ ...request, prompt: '猫a' }), 'requestTooLarge')
  assert.equal(models.imageRequestError({ prompt: '猫', style: '𠮷'.repeat(2000) }), null)
  assert.equal(models.imageRequestError({ prompt: '猫', style: '𠮷'.repeat(2001) }), 'styleTooLong')
})

test('追加参考图不恢复旧图，满额时不误报成功', () => {
  const first = models.appendReferences([], ['B'])
  const second = models.appendReferences(first.images, ['C'])
  assert.deepEqual(second.images, ['B', 'C'])
  const full = models.appendReferences(Array(9).fill('A'), ['B', 'C'])
  assert.equal(full.added, 1)
  assert.equal(full.overflow, true)
  assert.equal(models.appendReferences(full.images, ['D']).added, 0)
})

test('模型档位与比例到像素尺寸 12 组映射及反查', () => {
  assert.deepEqual(models.ASPECT_RATIO_IDS, ['auto', '1:1', '16:9', '9:16'])
  assert.equal(models.sizeForAspect('1k', 'auto'), 'auto')
  assert.equal(models.sizeForAspect('1k', '1:1'), '1024x1024')
  assert.equal(models.sizeForAspect('1k', '16:9'), '1536x864')
  assert.equal(models.sizeForAspect('1k', '9:16'), '864x1536')
  assert.equal(models.sizeForAspect('2k', '1:1'), '2048x2048')
  assert.equal(models.sizeForAspect('2k', '16:9'), '2560x1440')
  assert.equal(models.sizeForAspect('2k', '9:16'), '1440x2560')
  assert.equal(models.sizeForAspect('4k', '1:1'), '2880x2880')
  assert.equal(models.sizeForAspect('4k', '16:9'), '3840x2160')
  assert.equal(models.sizeForAspect('4k', '9:16'), '2160x3840')

  assert.equal(models.aspectForSize('2k', '2560x1440'), '16:9')
  assert.equal(models.aspectForSize('1k', 'auto'), 'auto')
  assert.equal(models.aspectForSize('1k', '1920x1080'), null, '自定义非预设尺寸返回 null')

  assert.deepEqual(models.splitImageModel('gpt-image-2.6-flare-4k'), {
    base: 'gpt-image-2.6-flare',
    tier: '4k',
  })
  assert.deepEqual(models.splitImageModel('gpt-image-2'), { base: 'gpt-image-2', tier: '1k' })
  assert.equal(models.composeImageModel('gpt-image-2', '2k'), 'gpt-image-2-2k')
  assert.equal(models.composeImageModel('gpt-image-2', '1k'), 'gpt-image-2')
})

test('质量选项随模型变化并归一 xhigh/max', () => {
  assert.equal(models.DEFAULT_IMAGE_MODEL, 'gpt-image-2.6-sunburst')
  assert.deepEqual(models.qualityOptionsForModel(models.DEFAULT_IMAGE_MODEL), ['auto', 'low', 'medium', 'high', 'xhigh', 'max'])
  assert.ok(models.supportsExtendedQuality('gpt-image-2.5-flare'))
  assert.ok(models.supportsExtendedQuality('gpt-image-2.6-sunburst-2k'))
  assert.ok(!models.supportsExtendedQuality('gpt-image-2'))
  assert.deepEqual(models.qualityOptionsForModel('gpt-image-2'), ['auto', 'low', 'medium', 'high'])
  assert.equal(models.normalizeQualityForModel('gpt-image-2', 'max'), 'high')
  assert.equal(models.normalizeQualityForModel('gpt-image-2', 'xhigh'), 'high')
  assert.equal(models.normalizeQualityForModel('gpt-image-2.6', 'max'), 'max')
  assert.equal(models.stylePresetByValue('nonexistent'), undefined)
  assert.equal(models.IMAGE_STYLE_PRESETS.length, 8)
})

test('buildJobsQuery 过滤默认参数并保留非默认筛选', () => {
  assert.deepEqual(models.buildJobsQuery({ page: 1, pageSize: 20, status: 'all', q: '  ', model: 'all' }), {
    page: '1',
    pageSize: '20',
  })
  assert.deepEqual(
    models.buildJobsQuery({ page: 3, pageSize: 20, status: 'failed', q: ' 猫 ', model: 'gpt-image-2' }),
    { page: '3', pageSize: '20', status: 'failed', q: '猫', model: 'gpt-image-2' }
  )
  assert.equal(models.formatBytes(1024 * 1024 * 2.43), '2.43 MB')
  assert.equal(models.formatDuration(25800), '25.8 s')
})

test('planRerunFromJob 区分文生图与图生图参考图可用性', () => {
  const genJob = makeJob({ mode: 'generate' })
  const hidden = { mode: 'generate', inputImages: ['data:image/png;base64,AA'] }
  const p1 = models.planRerunFromJob(genJob, hidden)
  assert.equal(p1.kind, 'submit')
  assert.equal(p1.request.model, 'gpt-image-2-2k')
  assert.equal(p1.request.size, '2048x2048')
  assert.equal(p1.request.inputImages, undefined)

  const editJob = makeJob({ mode: 'edit', inputImageCount: 2 })
  const blocked = models.planRerunFromJob(editJob, hidden)
  assert.equal(blocked.kind, 'fillOnly')
  assert.equal(blocked.request.inputImages, undefined)
  const p2 = models.planRerunFromJob(editJob, { ...hidden, mode: 'edit' })
  assert.equal(p2.kind, 'submit')
  assert.deepEqual(p2.request.inputImages, ['data:image/png;base64,AA'])
  assert.equal(p2.messageKey, 'usingCurrentRefs')

  const p3 = models.planRerunFromJob(editJob, { mode: 'edit', inputImages: [] })
  assert.equal(p3.kind, 'fillOnly', '图生图缺参考图时只回填不自动提交')
  assert.equal(p3.messageKey, 'missingReference')
  assert.equal(p3.request.inputImages, undefined)
})

test('用户标签 all 和全部模板是两个不同的筛选条件', () => {
  const list = [makeTemplate({ id: 1, tags: ['all'] }), makeTemplate({ id: 2, tags: ['other'] })]
  assert.deepEqual(templatesLib.selectTemplates(list, { tag: 'all' }).map(t => t.id), [1])
  assert.equal(templatesLib.selectTemplates(list, { tag: '' }).length, 2)
})

test('模板搜索、标签、收藏筛选与三种排序', () => {
  const list = [
    makeTemplate({ id: 1, name: '宠物写真', prompt: 'cat portrait', tags: ['宠物'], updatedAt: 100, usageCount: 5 }),
    makeTemplate({ id: 2, name: '海报设计', prompt: 'poster', tags: ['海报'], favorite: true, updatedAt: 200, usageCount: 1 }),
    makeTemplate({ id: 3, name: '风景摄影', prompt: 'mountain ＫＩＲＯ', tags: ['风景', '宠物'], updatedAt: 300, usageCount: 9 }),
  ]
  assert.equal(templatesLib.selectTemplates(list, { sort: 'updated' })[0].id, 3)
  assert.equal(templatesLib.selectTemplates(list, { sort: 'used' })[0].id, 3)
  assert.equal(templatesLib.selectTemplates(list, { favoriteOnly: true }).length, 1)
  assert.equal(templatesLib.selectTemplates(list, { tag: '宠物' }).length, 2)
  assert.equal(templatesLib.selectTemplates(list, { tag: 'pet' }).length, 0, '标签精确匹配而非子串')
  assert.equal(templatesLib.selectTemplates(list, { query: 'ｋｉｒｏ' })[0].id, 3, 'NFKC 全角归一匹配')

  const quick = templatesLib.pickQuickTemplates(
    [...list, ...Array.from({ length: 15 }, (_, i) => makeTemplate({ id: 10 + i, usageCount: i, name: `t${i}` }))],
    '',
    12
  )
  assert.equal(quick.length, 12)
  assert.equal(quick[0].id, 2, '收藏的模板排在第一位')
})

test('标签按 Unicode 码点截断，不拆开第 40 个字符', () => {
  const label = 'a'.repeat(39) + '𠮷'
  assert.deepEqual(templatesLib.parseTemplateTags(label + '尾'), [label])
})

test('三套灵感分别对应写实、商品、壁纸风格', () => {
  assert.deepEqual(
    templatesLib.INSPIRATION_STARTER_IDS.map(id => templatesLib.inspirationStyleId(id)),
    ['cinematic', 'commerce', 'wallpaper']
  )
})

test('标签解析最多 12 个、去重截断与精选模板 payload', () => {
  const tags = templatesLib.parseTemplateTags('人像，风景, 人像,  A  b；测试;超长标签'.padEnd(20, '字'))
  assert.ok(tags.length <= 12)
  assert.equal(new Set(tags.map((t) => t.toLowerCase())).size, tags.length)

  assert.equal(templatesLib.STARTER_METAS.length, 8)
  assert.deepEqual(templatesLib.INSPIRATION_STARTER_IDS, ['landscape', 'product', 'architecture'])
  for (const meta of templatesLib.STARTER_METAS) {
    const style = models.IMAGE_STYLE_PRESETS.find((s) => s.id === meta.styleId)
    assert.ok(style, `starter ${meta.id} 引用存在的风格预设`)
    const ratio = models.aspectForSize('1k', meta.size)
    assert.notEqual(ratio, null, `精选模板 ${meta.id} 的尺寸无法识别`)
    assert.equal(models.sizeForAspect('1k', ratio), meta.size)
    const payload = templatesLib.starterToTemplateUpsert(meta, zh.imageGen.starters[meta.id].prompt, style.value, ['精选示例'])
    assert.ok(payload.prompt.length > 0)
    assert.equal(payload.outputFormat, 'png')
    assert.equal(payload.size, meta.size)
  }
})

test('侧边栏「生图」菜单组装与 codexEnabled 关闭回退纯函数', () => {
  const mkItem = (key, label, icon = key) => ({
    key,
    label,
    icon,
    count: undefined,
    active: false,
    onClick: () => {},
  })
  const baseArgs = {
    credentials: mkItem('credentials', '账号管理'),
    apiKeys: mkItem('apikeys', 'API Keys'),
    daily: mkItem('daily', '使用日志'),
    models: mkItem('models', '模型列表'),
    chat: mkItem('chat', '对话'),
    imageGenLabel: zh.dashboard.navImageGen,
    imageGenIcon: 'image-icon',
    activeTab: 'credentials',
    onSelectImageGen: () => {},
  }

  const offItems = nav.buildMainNavItems({ ...baseArgs, codexEnabled: false })
  assert.deepEqual(offItems.map((i) => i.key), ['credentials', 'apikeys', 'daily', 'models', 'chat'])
  assert.ok(!offItems.some((i) => i.key === 'imagegen'))

  const onItems = nav.buildMainNavItems({ ...baseArgs, codexEnabled: true, activeTab: 'imagegen' })
  assert.deepEqual(onItems.map((i) => i.key), ['credentials', 'apikeys', 'daily', 'models', 'imagegen', 'chat'])
  assert.equal(onItems[4].label, '图片生成')
  assert.equal(onItems[4].active, true)

  assert.equal(nav.resolveDashboardTabAfterCodexToggle('imagegen', false), 'credentials')
  assert.equal(nav.resolveDashboardTabAfterCodexToggle('imagegen', true), 'imagegen')
  assert.equal(nav.resolveDashboardTabAfterCodexToggle('models', false), 'models')
})

test('zh.json 与 en.json 新增键严格对称且包含生图导航键', () => {
  // 全文件：英文的 i18next `_one`/`_other` 复数后缀对应中文基础键
  const zhKeys = flattenKeys(zh)
  const enKeys = flattenKeys(en).map((k) => k.replace(/_(one|other)$/, ''))
  assert.deepEqual([...new Set(zhKeys)].sort(), [...new Set(enKeys)].sort())
  // 新增 namespace 严格逐键完全对称（不含复数变体差异）
  assert.deepEqual(flattenKeys(zh.imageGen), flattenKeys(en.imageGen))
  assert.deepEqual(flattenKeys(zh.dashboard), flattenKeys(en.dashboard))
  assert.ok(zhKeys.includes('dashboard.navImageGen'))
  assert.equal(zh.dashboard.navImageGen, '图片生成')
  assert.equal(zh.imageGen.title, '图片生成')
  assert.equal(en.imageGen.title, 'Image Generation')
  assert.equal(en.dashboard.navImageGen, 'Image Generation')
  for (const meta of templatesLib.STARTER_METAS) {
    assert.ok(zh.imageGen.starters[meta.id]?.prompt)
    assert.ok(en.imageGen.starters[meta.id]?.prompt)
  }
})

test('鉴权图片只在持有期间共享，取消旧请求不能清掉同 ID 的新请求', async t => {
  const { createServer } = await import('vite')
  const server = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => null } })
  const images = await server.ssrLoadModule('/src/api/image-studio.ts')
  const requests = []
  t.mock.method(globalThis, 'fetch', (_, options) => new Promise(resolve => {
    requests.push({ ...options, finish: () => resolve(new Response('fixture')) })
  }))
  const first = images.acquireAssetObjectUrl('one', 'a')
  assert.equal(images.acquireAssetObjectUrl('one', 'b'), first)
  assert.equal(requests[0].cache, 'no-store')
  images.releaseAssetObjectUrl('a')
  assert.equal(requests[0].signal.aborted, false)
  images.releaseAssetObjectUrl('b')
  assert.equal(requests[0].signal.aborted, true)
  const next = images.acquireAssetObjectUrl('one', 'a')
  requests[0].finish()
  await assert.rejects(first, { name: 'AbortError' })
  assert.equal(images.acquireAssetObjectUrl('one', 'a'), next)
  requests[1].finish()
  const url = await next
  const revoke = t.mock.method(URL, 'revokeObjectURL')
  const direct = images.fetchAssetBlob('two')
  images.clearImageAssets()
  assert.equal(revoke.mock.calls[0].arguments[0], url)
  assert.equal(requests[2].signal.aborted, true)
  requests[2].finish()
  await assert.rejects(direct, { name: 'AbortError' })
})

test('Sidebar 真实 SSR 渲染随 codexEnabled 缓存显隐「生图」项', { timeout: 20000 }, async (t) => {
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: { getItem: () => null, setItem: () => {} },
  })
  const { createServer } = await import('vite')
  const { createElement: h } = await import('react')
  const { renderToStaticMarkup } = await import('react-dom/server')
  const { QueryClient, QueryClientProvider } = await import('@tanstack/react-query')

  const server = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  })
  t.after(() => server.close())

  const { Sidebar } = await server.ssrLoadModule('/src/components/dashboard/sidebar.tsx')
  const { useCodexEnabled } = await server.ssrLoadModule('/src/hooks/use-codex.ts')
  const { buildMainNavItems } = await server.ssrLoadModule('/src/components/dashboard/dashboard-nav.ts')
  const { Server: ServerIcon, Image: ImageIcon } = await import('lucide-react')

  function Probe({ activeTab }) {
    const { data } = useCodexEnabled()
    const codexOn = data?.enabled === true
    const mainItems = buildMainNavItems({
      credentials: { key: 'credentials', label: zh.dashboard.navCredentials, icon: ServerIcon, count: undefined, active: false, onClick: () => {} },
      apiKeys: { key: 'apikeys', label: 'API Keys', icon: ServerIcon, count: undefined, active: false, onClick: () => {} },
      daily: { key: 'daily', label: zh.dashboard.navDailyStats, icon: ServerIcon, count: undefined, active: false, onClick: () => {} },
      models: { key: 'models', label: zh.dashboard.navModels, icon: ServerIcon, count: undefined, active: false, onClick: () => {} },
      chat: { key: 'chat', label: zh.dashboard.navChat, icon: ServerIcon, count: undefined, active: false, onClick: () => {} },
      imageGenLabel: zh.dashboard.navImageGen,
      imageGenIcon: ImageIcon,
      codexEnabled: codexOn,
      activeTab,
      onSelectImageGen: () => {},
    })
    const navGroups = [
      { title: zh.dashboard.navMain, items: mainItems },
      { title: zh.dashboard.navSystem, items: [] },
    ]
    return h(Sidebar, {
      sidebarCollapsed: false,
      isDesktop: true,
      navGroups,
      serverInfo: { version: 'test' },
      serverInfoError: false,
      theme: 'light',
      toggleSidebarCollapsed: () => {},
      handleLogout: () => {},
      toggleTheme: () => {},
    })
  }

  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const renderWith = (enabled) => {
    client.setQueryData(['codexEnabled'], { enabled })
    return renderToStaticMarkup(h(QueryClientProvider, { client }, h(Probe, { activeTab: enabled ? 'imagegen' : 'credentials' })))
  }

  assert.ok(!renderWith(false).includes('>图片生成<'))
  assert.ok(renderWith(true).includes('>图片生成<'))
})
