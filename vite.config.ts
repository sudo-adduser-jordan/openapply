import { fileURLToPath, URL } from 'node:url'
import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig, loadEnv } from 'vite'
import { VitePWA } from 'vite-plugin-pwa'

export default defineConfig(({ mode }) => {
    const host = process.env.TAURI_DEV_HOST
    const env = loadEnv(mode, process.cwd(), '')
    const isPages = mode === 'github-pages'

    const pwa = VitePWA({
        registerType: 'autoUpdate',
        injectRegister: 'auto',
        manifest: {
            name: 'OpenApply',
            short_name: 'OpenApply',
            description: 'Explore, search, and find your next job.',
            display: 'standalone',
            start_url: './',
            scope: './',
            theme_color: '#050506',
            background_color: '#050506',
            icons: [
                {
                    src: 'icons/favicon-192x192.png',
                    sizes: '192x192',
                    type: 'image/png',
                },
                {
                    src: 'icons/favicon-512x512.png',
                    sizes: '512x512',
                    type: 'image/png',
                },
                {
                    src: 'icons/maskable-512x512.png',
                    sizes: '512x512',
                    type: 'image/png',
                    purpose: 'maskable',
                },
            ],
        },
        workbox: {
            globPatterns: ['**/*.{js,css,html,ico,png,svg,webmanifest,woff,woff2,wasm}'],
            maximumFileSizeToCacheInBytes: 10 * 1024 * 1024,
            navigateFallback: 'index.html',
            runtimeCaching: [
                {
                    urlPattern:
                        /^https:\/\/(github\.com\/sudo-adduser-jordan\/openats|raw\.githubusercontent\.com\/sudo-adduser-jordan\/openats)\/.*\.parquet(?:$|\?)/,
                    handler: 'NetworkFirst',
                    options: {
                        cacheName: 'openapply-openats-parquet',
                        networkTimeoutSeconds: 15,
                        cacheableResponse: {
                            statuses: [0, 200],
                        },
                        expiration: {
                            maxEntries: 12,
                            maxAgeSeconds: 60 * 60 * 24,
                        },
                    },
                },
            ],
        },
        devOptions: {
            enabled: false,
        },
    })

    return {
        base: env.VITE_BASE_PATH || (isPages ? '/openapply/' : '/'),
        plugins: [react(), tailwindcss(), ...(isPages ? [pwa] : [])],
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
