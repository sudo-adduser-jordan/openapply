import { describe, expect, it, vi } from 'vitest'
import { installReloadShortcut } from '@/lib/keyboard-shortcuts'

describe('installReloadShortcut', () => {
    it('reloads on Ctrl+R and Meta+R', () => {
        const reload = vi.fn()
        const cleanup = installReloadShortcut(reload)

        const ctrlR = new KeyboardEvent('keydown', { key: 'r', ctrlKey: true, cancelable: true })
        window.dispatchEvent(ctrlR)
        expect(reload).toHaveBeenCalledTimes(1)
        expect(ctrlR.defaultPrevented).toBe(true)

        window.dispatchEvent(new KeyboardEvent('keydown', { key: 'R', metaKey: true, cancelable: true }))
        expect(reload).toHaveBeenCalledTimes(2)

        cleanup()
    })

    it('ignores modified or unrelated key combinations', () => {
        const reload = vi.fn()
        const cleanup = installReloadShortcut(reload)

        window.dispatchEvent(
            new KeyboardEvent('keydown', { key: 'r', ctrlKey: true, shiftKey: true, cancelable: true }),
        )
        window.dispatchEvent(new KeyboardEvent('keydown', { key: 'r', ctrlKey: true, altKey: true }))
        window.dispatchEvent(new KeyboardEvent('keydown', { key: 'r' }))
        window.dispatchEvent(new KeyboardEvent('keydown', { key: 't', ctrlKey: true }))
        expect(reload).not.toHaveBeenCalled()

        cleanup()
        window.dispatchEvent(new KeyboardEvent('keydown', { key: 'r', ctrlKey: true }))
        expect(reload).not.toHaveBeenCalled()
    })
})
