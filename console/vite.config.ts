import path from 'node:path'
import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'
import { thirdPartyNotices } from './notices.ts'

export default defineConfig({
  // thirdPartyNotices writes the licences of what the bundle holds (notices.ts).
  plugins: [react(), tailwindcss(), thirdPartyNotices()],
  resolve: {
    alias: { '@': path.resolve(import.meta.dirname, './src') },
  },
  server: {
    // The control plane serves the Admin API; the console is a pure client of it.
    proxy: { '/admin': 'http://localhost:8081' },
  },
  build: {
    // The vendor chunk (React, Radix, i18next, TanStack Query) is about 560 kB, 180 kB
    // gzipped; it is cached separately, so the warning threshold sits just above it.
    chunkSizeWarningLimit: 600,
    rolldownOptions: {
      // Third-party code changes rarely: a separate chunk stays cached across releases.
      // The chart libraries (Recharts and its d3 parts) serve only the usage page: their
      // own chunk loads with it, not at start; CodeMirror likewise serves only the policy
      // editor, and mdlib-pure only the documentation and the chat.
      output: {
        codeSplitting: {
          groups: [
            { name: 'charts', test: /node_modules[\\/](recharts|d3-|victory-vendor|decimal\.js-light|internmap|es-toolkit|immer|reselect|redux|@reduxjs|react-redux|eventemitter3|tiny-invariant)/, priority: 1, includeDependenciesRecursively: false },
            { name: 'editor', test: /node_modules[\\/](@codemirror|@lezer|crelt|style-mod|w3c-keyname|@marijn)/, priority: 1, includeDependenciesRecursively: false },
            { name: 'markdown', test: /node_modules[\\/]mdlib-pure/, priority: 1, includeDependenciesRecursively: false },
            { name: 'vendor', test: /node_modules/ },
          ],
        },
      },
    },
  },
  // `vite preview` serves the production build with the same proxy.
  preview: {
    proxy: { '/admin': 'http://localhost:8081' },
  },
  test: {
    environment: 'jsdom',
    globals: false,
    setupFiles: ['src/test/setup.ts'],
  },
})
