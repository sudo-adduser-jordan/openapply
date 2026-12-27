import js from '@eslint/js'
import { defineConfig, globalIgnores } from 'eslint/config'
import reactHooks from 'eslint-plugin-react-hooks'
import reactRefresh from 'eslint-plugin-react-refresh'
import globals from 'globals'
import tseslint from 'typescript-eslint'

export default defineConfig([
    globalIgnores(['dist', 'node_modules', 'target', 'src-tauri', 'v1', 'coverage', '.task']),
    {
        files: ['**/*.{ts,tsx}'],
        extends: [
            js.configs.recommended,
            tseslint.configs.recommended,
            reactHooks.configs.flat.recommended,
            reactRefresh.configs.vite,
        ],
        languageOptions: {
            ecmaVersion: 2022,
            globals: globals.browser,
        },
        rules: {
            'react-refresh/only-export-components': [
                'warn',
                {
                    allowConstantExport: true,
                    allowCompoundComponents: true,
                    allowExportNames: ['EMPTY_FILTERS', 'countActiveFilters', 'MOBILE_NAV_ITEMS', 'FOOTER_NAV_ITEMS', 'useData'],
                },
            ],
        },
    },
    {
        files: ['vite.config.ts', 'vitest.config.ts'],
        languageOptions: {
            globals: globals.node,
        },
    },
    {
        files: ['public/theme-init.js'],
        extends: [js.configs.recommended],
        languageOptions: {
            ecmaVersion: 2022,
            sourceType: 'script',
            globals: globals.browser,
        },
    },
])
