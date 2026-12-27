import { invoke } from '@tauri-apps/api/core'
import { IS_STATIC_PARQUET } from '@/lib/data-source'

export function isExternalUrl(url: string): boolean {
    return /^https?:\/\//i.test(url)
}

export async function openExternalUrl(url: string): Promise<void> {
    if (!isExternalUrl(url)) return
    if (IS_STATIC_PARQUET) {
        window.open(url, '_blank', 'noopener,noreferrer')
        return
    }
    try {
        await invoke('open_external', { url })
    } catch (error) {
        console.error('Failed to open external link', error)
    }
}

export function installExternalLinkHandler(): () => void {
    const handleNavigation = (event: MouseEvent) => {
        const allowedButton = event.type === 'auxclick' ? event.button === 1 : event.button === 0
        if (event.defaultPrevented || !allowedButton || !(event.target instanceof Element)) return
        const anchor = event.target.closest('a[href]')
        if (!(anchor instanceof HTMLAnchorElement)) return
        const href = anchor.getAttribute('href')
        if (!href || !isExternalUrl(href)) return
        event.preventDefault()
        void openExternalUrl(href)
    }

    document.addEventListener('click', handleNavigation, true)
    document.addEventListener('auxclick', handleNavigation, true)
    return () => {
        document.removeEventListener('click', handleNavigation, true)
        document.removeEventListener('auxclick', handleNavigation, true)
    }
}
