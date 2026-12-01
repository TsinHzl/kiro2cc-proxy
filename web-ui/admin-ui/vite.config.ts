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
