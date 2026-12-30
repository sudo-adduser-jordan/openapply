import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { CollectionStatusBar } from '@/components/CollectionStatusBar'
import {
    cancelOpenatsCollection,
    getOpenatsCollections,
    pauseOpenatsCollection,
    resumeOpenatsCollection,
} from '@/lib/backend'
import type { OpenatsCollectionsSnapshot } from '@/types'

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
    cancelOpenatsCollection: vi.fn(),
    getOpenatsCollections: vi.fn(),
    getOpenatsProgress: vi.fn().mockResolvedValue(null),
    pauseOpenatsCollection: vi.fn(),
    resumeOpenatsCollection: vi.fn(),
}))

describe('CollectionStatusBar', () => {
    afterEach(() => {
        eventBus.reset()
    })

    it('shows every running collection with its own pause toggle', async () => {
        const allJob = {
            id: 1,
            key: 'all',
            kind: 'all',
            targets: [],
            label: 'All companies',
            paused: false,
            progress: {
                processed: 1,
                total: 4,
                jobs_collected: 2,
                jobs_persisted: 1,
                failures: 0,
                done: false,
                paused: false,
                job_id: 1,
            },
        }
        const watchlistJob = {
            id: 2,
            key: 'watchlist:1000',
            kind: 'watchlist',
            targets: ['1000'],
            label: 'Watchlist: 1000',
            paused: false,
            progress: {
                processed: 2,
                total: 4,
                jobs_collected: 5,
                jobs_persisted: 5,
                failures: 0,
                done: false,
                paused: false,
                job_id: 2,
            },
        }
        vi.mocked(getOpenatsCollections).mockResolvedValue({
            revision: 1,
            active: [allJob, watchlistJob],
            queued: [],
            last_finished: null,
        })
        vi.mocked(pauseOpenatsCollection).mockResolvedValue(true)
        vi.mocked(resumeOpenatsCollection).mockResolvedValue(true)
        render(<CollectionStatusBar />)

        const allGroup = await screen.findByRole('group', { name: 'Collection All companies' })
        const watchlistGroup = screen.getByRole('group', { name: 'Collection Watchlist: 1000' })
        expect(within(allGroup).getByText('Collecting jobs…')).toBeInTheDocument()
        expect(within(allGroup).queryByRole('button', { name: 'Cancel All companies' })).not.toBeInTheDocument()
        expect(within(watchlistGroup).queryByRole('button', { name: 'Cancel Watchlist: 1000' })).not.toBeInTheDocument()
        expect(within(allGroup).getByText(/1 \/ 4 companies/)).toBeInTheDocument()
        expect(within(watchlistGroup).getByText(/2 \/ 4 companies/)).toBeInTheDocument()
        expect(
            screen.getByRole('progressbar', { name: 'Collection progress: All companies' }),
        ).toHaveAttribute('aria-valuetext', '25%')
        expect(
            screen.getByRole('progressbar', { name: 'Collection progress: Watchlist: 1000' }),
        ).toHaveAttribute('aria-valuetext', '50%')

        fireEvent.click(within(watchlistGroup).getByRole('button', { name: 'Pause Watchlist: 1000' }))
        await waitFor(() => {
            expect(pauseOpenatsCollection).toHaveBeenCalledWith(2)
        })
        expect(pauseOpenatsCollection).not.toHaveBeenCalledWith(1)

        const pausedSnapshot: OpenatsCollectionsSnapshot = {
            revision: 2,
            active: [
                allJob,
                {
                    ...watchlistJob,
                    paused: true,
                    progress: { ...watchlistJob.progress, paused: true },
                },
            ],
            queued: [],
            last_finished: null,
        }
        await act(async () => {
            eventBus.emit('openats-collections', pausedSnapshot)
        })

        expect(
            await within(watchlistGroup).findByRole('button', { name: 'Resume Watchlist: 1000' }),
        ).toBeInTheDocument()
        expect(within(watchlistGroup).getByRole('button', { name: 'Cancel Watchlist: 1000' })).toBeInTheDocument()
        expect(within(watchlistGroup).getByText('Collection paused')).toBeInTheDocument()
        expect(
            screen.getByRole('progressbar', { name: 'Collection progress: Watchlist: 1000' }),
        ).toHaveAttribute('aria-valuetext', '50% paused')
        expect(within(allGroup).getByRole('button', { name: 'Pause All companies' })).toBeInTheDocument()
        expect(within(allGroup).queryByRole('button', { name: 'Cancel All companies' })).not.toBeInTheDocument()

        fireEvent.click(within(watchlistGroup).getByRole('button', { name: 'Resume Watchlist: 1000' }))
        await waitFor(() => {
            expect(resumeOpenatsCollection).toHaveBeenCalledWith(2)
        })

        await act(async () => {
            eventBus.emit('openats-progress', {
                ...watchlistJob.progress,
                processed: 3,
                jobs_collected: 6,
                jobs_persisted: 6,
                paused: false,
                job_id: 2,
            })
        })
        expect(await within(watchlistGroup).findByText(/3 \/ 4 companies/)).toBeInTheDocument()
        expect(within(watchlistGroup).queryByRole('button', { name: 'Cancel Watchlist: 1000' })).not.toBeInTheDocument()
    })

    it('shows Cancel only while paused and cancels the paused collection', async () => {
        vi.mocked(getOpenatsCollections).mockResolvedValue({
            revision: 1,
            active: [
                {
                    id: 3,
                    key: 'all',
                    kind: 'all',
                    targets: [],
                    label: 'All companies',
                    paused: true,
                    progress: {
                        processed: 1,
                        total: 4,
                        jobs_collected: 2,
                        jobs_persisted: 1,
                        failures: 0,
                        done: false,
                        paused: true,
                        job_id: 3,
                    },
                },
            ],
            queued: [],
            last_finished: null,
        })
        vi.mocked(cancelOpenatsCollection).mockResolvedValue(true)
        render(<CollectionStatusBar />)

        const group = await screen.findByRole('group', { name: 'Collection All companies' })
        const cancel = within(group).getByRole('button', { name: 'Cancel All companies' })
        fireEvent.click(cancel)
        await waitFor(() => {
            expect(cancelOpenatsCollection).toHaveBeenCalledWith(3)
        })
    })

    it('shows a fallback row for progress events before the collections snapshot loads', async () => {
        vi.mocked(getOpenatsCollections).mockResolvedValue({
            revision: 0,
            active: [],
            queued: [],
            last_finished: null,
        })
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

        const group = await screen.findByRole('group', { name: 'Collection Company: acme' })
        expect(within(group).getByText('Collecting jobs…')).toBeInTheDocument()
        expect(screen.getByRole('progressbar', { name: 'Collection progress: Company: acme' })).toHaveAttribute(
            'aria-valuetext',
            '25%',
        )

        fireEvent.click(screen.getByRole('button', { name: 'Pause Company: acme' }))
        await waitFor(() => {
            expect(pauseOpenatsCollection).toHaveBeenCalledWith(undefined)
        })

        await act(async () => {
            eventBus.emit('openats-progress', { ...activeProgress, paused: true })
        })

        expect(await within(group).findByText('Collection paused')).toBeInTheDocument()
        expect(within(group).getByRole('button', { name: 'Resume Company: acme' })).toBeInTheDocument()
        expect(screen.getByRole('progressbar', { name: 'Collection progress: Company: acme' })).toHaveAttribute(
            'aria-valuetext',
            '25% paused',
        )

        fireEvent.click(screen.getByRole('button', { name: 'Resume Company: acme' }))
        await waitFor(() => {
            expect(resumeOpenatsCollection).toHaveBeenCalledWith(undefined)
        })
    })
})
