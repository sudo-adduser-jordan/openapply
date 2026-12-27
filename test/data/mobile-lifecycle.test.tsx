import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { render, waitFor } from '@testing-library/react'
import { DataProvider } from '@/data/DataProvider'

const backend = vi.hoisted(() => ({
    loadJobs: vi.fn(),
    loadWatchlists: vi.fn(),
    loadCompanies: vi.fn(),
    loadAts: vi.fn(),
    pauseOpenatsForBackground: vi.fn(),
    resumeOpenatsFromBackground: vi.fn(),
}))

vi.mock('@/lib/backend', () => backend)

vi.mock('@tauri-apps/api/event', () => ({
    listen: vi.fn(async () => () => undefined),
}))

const originalUserAgent = navigator.userAgent
const originalVisibility = Object.getOwnPropertyDescriptor(document, 'visibilityState')

function setUserAgent(value: string) {
    Object.defineProperty(navigator, 'userAgent', {
        configurable: true,
        value,
    })
}

function setVisibility(value: DocumentVisibilityState) {
    Object.defineProperty(document, 'visibilityState', {
        configurable: true,
        value,
    })
}

describe('DataProvider mobile lifecycle', () => {
    beforeEach(() => {
        vi.clearAllMocks()
        backend.loadJobs.mockResolvedValue([])
        backend.loadWatchlists.mockResolvedValue([])
        backend.loadCompanies.mockResolvedValue([])
        backend.loadAts.mockResolvedValue([])
        backend.pauseOpenatsForBackground.mockResolvedValue([1])
        backend.resumeOpenatsFromBackground.mockResolvedValue(true)
        setVisibility('visible')
    })

    afterEach(() => {
        setUserAgent(originalUserAgent)
        if (originalVisibility) Object.defineProperty(document, 'visibilityState', originalVisibility)
        else Reflect.deleteProperty(document, 'visibilityState')
    })

    it('pauses on Android background and refreshes after resuming in foreground', async () => {
        setUserAgent('Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36')
        render(
            <DataProvider>
                <div />
            </DataProvider>
        )
        await waitFor(() => expect(backend.loadJobs).toHaveBeenCalledTimes(1))

        setVisibility('hidden')
        document.dispatchEvent(new Event('visibilitychange'))
        await waitFor(() => expect(backend.pauseOpenatsForBackground).toHaveBeenCalledTimes(1))

        setVisibility('visible')
        document.dispatchEvent(new Event('visibilitychange'))
        await waitFor(() => expect(backend.resumeOpenatsFromBackground).toHaveBeenCalledTimes(1))
        await waitFor(() => expect(backend.loadJobs).toHaveBeenCalledTimes(2))
    })

    it('ignores visibility changes on non-Android targets', async () => {
        setUserAgent('Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36')
        render(
            <DataProvider>
                <div />
            </DataProvider>
        )
        await waitFor(() => expect(backend.loadJobs).toHaveBeenCalledTimes(1))

        setVisibility('hidden')
        document.dispatchEvent(new Event('visibilitychange'))
        setVisibility('visible')
        document.dispatchEvent(new Event('visibilitychange'))

        expect(backend.pauseOpenatsForBackground).not.toHaveBeenCalled()
        expect(backend.resumeOpenatsFromBackground).not.toHaveBeenCalled()
    })
})
