import { afterEach, describe, expect, it, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { installExternalLinkHandler } from '@/lib/external-links'

vi.mock('@tauri-apps/api/core', () => ({
    invoke: vi.fn(),
}))

const mockedInvoke = vi.mocked(invoke)
let uninstall: (() => void) | null = null

afterEach(() => {
    uninstall?.()
    uninstall = null
    document.body.innerHTML = ''
    vi.clearAllMocks()
})

describe('installExternalLinkHandler', () => {
    it('opens external links through the Rust command and blocks webview navigation', () => {
        uninstall = installExternalLinkHandler()
        mockedInvoke.mockResolvedValue(undefined)
        document.body.innerHTML = '<a id="link" href="https://example.test/job" target="_blank"><span id="label">Job</span></a>'

        const event = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
        document.getElementById('label')!.dispatchEvent(event)

        expect(event.defaultPrevented).toBe(true)
        expect(mockedInvoke).toHaveBeenCalledWith('open_external', { url: 'https://example.test/job' })
    })

    it('leaves relative links to the router', () => {
        uninstall = installExternalLinkHandler()
        document.body.innerHTML = '<a id="link" href="/jobs">Jobs</a>'

        const link = document.getElementById('link')!
        link.addEventListener('click', (event) => event.preventDefault())
        const event = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
        link.dispatchEvent(event)

        expect(mockedInvoke).not.toHaveBeenCalled()
    })

    it('does not navigate the webview when the command fails', async () => {
        uninstall = installExternalLinkHandler()
        mockedInvoke.mockRejectedValue(new Error('not in tauri'))
        const open = vi.spyOn(window, 'open').mockReturnValue(null)
        const error = vi.spyOn(console, 'error').mockImplementation(() => undefined)
        document.body.innerHTML = '<a id="link" href="https://example.test/job">Job</a>'

        const event = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
        document.getElementById('link')!.dispatchEvent(event)
        await Promise.resolve()

        expect(event.defaultPrevented).toBe(true)
        expect(open).not.toHaveBeenCalled()
        expect(error).toHaveBeenCalled()
        open.mockRestore()
        error.mockRestore()
    })
})
