import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react-swc'
import path from 'path'

export default defineConfig({
  plugins: [react()],
  base: '/admin/',
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './src'),
    },
  },
  server: {
    proxy: {
      '/api': {
        target: 'http://localhost:5678',
        changeOrigin: true,
      },
      // 对话页直接调用 Anthropic 兼容端点
      '/v1': {
        target: 'http://localhost:5678',
        changeOrigin: true,
      },
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes('/src/i18n/locales/')) {
            return 'app-locales'
          }
          if (id.includes('/src/components/docs/')) {
            return 'app-docs'
          }
          // 高亮模块与其依赖 highlight.js 合并为独立懒加载块：
          // 若只把 node_modules 拆出，highlight.ts 留在 app-playground 内会静态引入它，
          // 导致高亮库仍随对话页首屏加载。两者同块后整块只在出现代码块时按需拉取
          if (id.includes('/node_modules/highlight.js/') || id.includes('/playground/highlight.ts')) {
            return 'app-highlight'
          }
          // mermaid 渲染模块同理：只把入口放独立块，图表依赖留给 Rollup 按动态 import 自然拆分，
          // 避免把 mermaid 全部图表塞进同 chunk 随首张图一起拉取
          if (id.includes('/playground/mermaid-render.ts')) {
            return 'app-mermaid'
          }
          if (id.includes('/src/components/playground/')) {
            return 'app-playground'
          }
          if (!id.includes('node_modules')) return
          if (id.includes('/node_modules/react/') || id.includes('/node_modules/react-dom/') || id.includes('/node_modules/scheduler/')) {
            return 'vendor-react'
          }
          if (id.includes('/node_modules/@radix-ui/')) {
            return 'vendor-radix'
          }
          if (id.includes('/node_modules/lucide-react/')) {
            return 'vendor-icons'
          }
          if (id.includes('/node_modules/i18next/') || id.includes('/node_modules/react-i18next/')) {
            return 'vendor-i18n'
          }
          if (id.includes('/node_modules/@tanstack/') || id.includes('/node_modules/axios/')) {
            return 'vendor-data'
          }
        },
      },
    },
  },
})
