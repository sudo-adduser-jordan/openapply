'use client'

import { useCallback, useEffect, useState } from 'react'
import {
    applyTheme,
    getResolvedTheme,
    getStoredThemePreference,
    getSystemTheme,
    setThemePreference,
    subscribeToSystemTheme,
    THEME_STORAGE_KEY,
    type Theme,
} from '@/lib/theme'
import { SunIcon, MoonIcon } from './icons'

function readCurrentTheme(): Theme {
    const attribute = document.documentElement.getAttribute('data-theme')
    if (attribute === 'light' || attribute === 'dark') return attribute
    return getResolvedTheme()
}

export function ThemeToggle() {
    const [theme, setTheme] = useState<Theme>(readCurrentTheme)

    useEffect(() => {
        const syncFromPreference = () => {
            const preference = getStoredThemePreference()
            const resolved = preference ?? getSystemTheme()
            setTheme(resolved)
            applyTheme(resolved, preference)
        }
        const handleStorage = (event: StorageEvent) => {
            if (event.key === null || event.key === THEME_STORAGE_KEY) syncFromPreference()
        }
        window.addEventListener('storage', handleStorage)
        const unsubscribe = subscribeToSystemTheme((resolved) => {
            setTheme(resolved)
            applyTheme(resolved, null)
        })
        return () => {
            window.removeEventListener('storage', handleStorage)
            unsubscribe()
        }
    }, [])

    const toggle = useCallback(() => {
        const next: Theme = theme === 'dark' ? 'light' : 'dark'
        setTheme(next)
        setThemePreference(next)
    }, [theme])

    const label = theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme'

    return (
        <button
            type='button'
            onClick={toggle}
            aria-label={label}
            title={label}
            className='inline-flex size-9 items-center justify-center rounded-md text-[var(--ink-mute)] transition-colors hover:bg-[var(--paper-3)] hover:text-[var(--ink)] focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[color:var(--brand)]'
        >
            {theme === 'dark' ? <MoonIcon width={17} height={17} /> : <SunIcon width={17} height={17} />}
        </button>
    )
}
