import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { CollectionStatusBar } from '@/components/CollectionStatusBar'
import { pauseOpenatsCollection, resumeOpenatsCollection } from '@/lib/backend'

const eventBus = vi.hoisted(() => {
    const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>()
    return {
        emit(event: string, payload: unknown) {
            for (const handler of listeners.get(event) ?? []) handler({ payload })
        },
        listeners,
        reset() {
            listeners.clear()
        },
    }
})

vi.mock('@tauri-apps/api/event', () => ({
    listen: vi.fn(async (event: string, handler: (event: { payload: unknown }) => void) => {
        const handlers = eventBus.listeners.get(event) ?? new Set()
        handlers.add(handler)
        eventBus.listeners.set(event, handlers)
        return () => {
            handlers.delete(handler)
        }
    }),
}))

vi.mock('@/lib/backend', () => ({
    getOpenatsProgress: vi.fn().mockResolvedValue(null),
    pauseOpenatsCollection: vi.fn(),
    resumeOpenatsCollection: vi.fn(),
}))

describe('CollectionStatusBar', () => {
    afterEach(() => {
        eventBus.reset()
    })

    it('pauses and resumes collection from the header status strip', async () => {
        vi.mocked(pauseOpenatsCollection).mockResolvedValue(true)
        vi.mocked(resumeOpenatsCollection).mockResolvedValue(true)
        render(<CollectionStatusBar />)

        const activeProgress = {
            processed: 3,
            total: 12,
            jobs_collected: 7,
            jobs_persisted: 5,
            failures: 1,
            ats: 'greenhouse',
            slug: 'acme',
            done: false,
            paused: false,
        }
        await act(async () => {
            eventBus.emit('openats-progress', activeProgress)
        })

        expect(await screen.findByText('Collecting jobs…')).toBeInTheDocument()
        expect(screen.getByRole('progressbar', { name: 'Collection status' })).toHaveAttribute(
            'aria-valuetext',
            '25%',
        )

        fireEvent.click(screen.getByRole('button', { name: 'Pause collection' }))
        await waitFor(() => {
            expect(pauseOpenatsCollection).toHaveBeenCalled()
        })

        await act(async () => {
            eventBus.emit('openats-progress', { ...activeProgress, paused: true })
        })

        expect(await screen.findByText('Collection paused')).toBeInTheDocument()
        expect(screen.getByRole('button', { name: 'Resume collection' })).toBeInTheDocument()
        expect(screen.getByRole('progressbar', { name: 'Collection status' })).toHaveAttribute(
            'aria-valuetext',
            '25% paused',
        )

        fireEvent.click(screen.getByRole('button', { name: 'Resume collection' }))
        await waitFor(() => {
            expect(resumeOpenatsCollection).toHaveBeenCalled()
        })

        await act(async () => {
            eventBus.emit('openats-progress', activeProgress)
        })

        expect(await screen.findByRole('button', { name: 'Pause collection' })).toBeInTheDocument()
        expect(screen.getByText('Collecting jobs…')).toBeInTheDocument()
    })
})
