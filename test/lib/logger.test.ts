import { afterEach, describe, expect, it, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { logError, logInfo } from '@/lib/logger'

vi.mock('@tauri-apps/api/core', () => ({
    invoke: vi.fn(),
}))

const mockedInvoke = vi.mocked(invoke)

afterEach(() => {
    delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__
    vi.clearAllMocks()
    vi.restoreAllMocks()
})

describe('frontend logger', () => {
    it('writes structured JSON fallback events outside Tauri', () => {
        const error = vi.spyOn(console, 'error').mockImplementation(() => undefined)
        logError('local_storage_write', new Error('quota exceeded'), { operation: 'save' })

        expect(error).toHaveBeenCalledTimes(1)
        const event = JSON.parse(String(error.mock.calls[0][0])) as Record<string, unknown>
        expect(event.event).toBe('local_storage_write')
        expect(event.outcome).toBe('error')
        expect(event.level).toBe('error')
        expect(event.source).toBe('frontend')
        expect(event.operation).toBe('save')
        expect(event.error_type).toBe('Error')
        expect(event.error_message).toBe('quota exceeded')
        expect(typeof event.timestamp).toBe('string')
    })

    it('sends structured events through the Tauri command', () => {
        Object.defineProperty(window, '__TAURI_INTERNALS__', {
            value: {},
            configurable: true,
        })
        mockedInvoke.mockResolvedValue(undefined)
        logInfo('collection_started', { kind: 'all' })

        expect(mockedInvoke).toHaveBeenCalledWith('log_frontend_event', {
            event: 'collection_started',
            outcome: 'success',
            fields: { kind: 'all', source: 'frontend' },
        })
    })
})
