'use client'

import { useCallback, useState, useEffect } from 'react'
import { SunIcon, MoonIcon } from './icons'

export function ThemeToggle() {
    const [theme, setTheme] = useState<'light' | 'dark'>('dark')

    useEffect(() => {
        const current = document.documentElement.getAttribute('data-theme')
        if (current === 'light' || current === 'dark') setTheme(current)
    }, [])

    const toggle = useCallback(() => {
        const next = theme === 'dark' ? 'light' : 'dark'
        setTheme(next)
        document.documentElement.setAttribute('data-theme', next)
        try {
            localStorage.setItem('theme', next)
        } catch {
            /* localStorage may be unavailable */
        }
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
