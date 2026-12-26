import { fileURLToPath, URL } from 'node:url'
import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig, loadEnv } from 'vite'

export default defineConfig(({ mode }) => {
    const host = process.env.TAURI_DEV_HOST
    const env = loadEnv(mode, process.cwd(), '')
    const isPages = mode === 'github-pages'

    return {
        base: env.VITE_BASE_PATH || (isPages ? '/openapply/' : '/'),
        plugins: [react(), tailwindcss()],
        clearScreen: false,
        resolve: {
            alias: {
                '@': fileURLToPath(new URL('./src', import.meta.url)),
            },
        },
        server: {
            port: 1420,
            strictPort: true,
            host: host || false,
            hmr: host
                ? {
                      protocol: 'ws',
                      host,
                      port: 1421,
                  }
                : undefined,
            watch: {
                ignored: ['**/src-tauri/**', '**/crates/**', '**/v1/**'],
            },
        },
        envPrefix: ['VITE_', 'TAURI_ENV_*'],
        build: {
            target: process.env.TAURI_ENV_PLATFORM === 'windows' ? 'chrome105' : 'safari13',
            minify: !process.env.TAURI_ENV_DEBUG,
            sourcemap: Boolean(process.env.TAURI_ENV_DEBUG),
        },
    }
})
