export type Theme = 'light' | 'dark'

export const THEME_STORAGE_KEY = 'theme'

export function getSystemTheme(): Theme {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
        return 'dark'
    }
    return window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark'
}

export function getStoredThemePreference(): Theme | null {
    try {
        const value = localStorage.getItem(THEME_STORAGE_KEY)
        return value === 'light' || value === 'dark' ? value : null
    } catch {
        return null
    }
}

export function getResolvedTheme(): Theme {
    return getStoredThemePreference() ?? getSystemTheme()
}

export function applyTheme(theme: Theme, preference: Theme | null = getStoredThemePreference()): void {
    document.documentElement.setAttribute('data-theme', theme)
    const meta = document.querySelector<HTMLMetaElement>('meta[name="color-scheme"]')
    if (meta) {
        meta.setAttribute('content', preference ?? 'light dark')
    }
    const themeColor = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]')
    if (themeColor) {
        themeColor.setAttribute('content', theme === 'light' ? '#efebe3' : '#050506')
    }
}

export function initializeTheme(): Theme {
    const preference = getStoredThemePreference()
    const theme = preference ?? getSystemTheme()
    applyTheme(theme, preference)
    return theme
}

export function setThemePreference(target: Theme): Theme {
    const system = getSystemTheme()
    const preference = target === system ? null : target
    try {
        if (preference) {
            localStorage.setItem(THEME_STORAGE_KEY, preference)
        } else {
            localStorage.removeItem(THEME_STORAGE_KEY)
        }
    } catch {
        // Storage may be unavailable; the theme still applies for this session.
    }
    applyTheme(target, preference)
    return target
}

export function subscribeToSystemTheme(onChange: (theme: Theme) => void): () => void {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
        return () => {}
    }
    const query = window.matchMedia('(prefers-color-scheme: light)')
    const handleChange = (event: MediaQueryListEvent) => {
        if (!getStoredThemePreference()) {
            onChange(event.matches ? 'light' : 'dark')
        }
    }
    query.addEventListener('change', handleChange)
    return () => query.removeEventListener('change', handleChange)
}
