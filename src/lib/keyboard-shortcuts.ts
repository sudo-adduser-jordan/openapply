export function installReloadShortcut(reload: () => void = () => window.location.reload()): () => void {
    const handleKeyDown = (event: KeyboardEvent) => {
        if (event.defaultPrevented || event.repeat) return
        if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey) return
        if (event.key.toLowerCase() !== 'r') return
        event.preventDefault()
        reload()
    }

    window.addEventListener('keydown', handleKeyDown)
    return () => window.removeEventListener('keydown', handleKeyDown)
}
