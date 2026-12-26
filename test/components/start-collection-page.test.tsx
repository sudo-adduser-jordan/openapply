import { beforeEach, describe, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import App from '@/App'
import { DataProvider } from '@/data/DataProvider'
import type { JobMarker } from '@/types'

const backend = vi.hoisted(() => ({
    loadJobs: vi.fn(),
    loadWatchlists: vi.fn(),
    loadCompanies: vi.fn(),
    loadAts: vi.fn(),
    collectAll: vi.fn(),
    enqueueCollection: vi.fn(),
    getOpenatsQueue: vi.fn(),
    getOpenatsProgress: vi.fn(),
    removeQueuedCollection: vi.fn(),
    pauseOpenatsCollection: vi.fn(),
    resumeOpenatsCollection: vi.fn(),
    cancelOpenatsCollection: vi.fn(),
    collectCompany: vi.fn(),
    dumpOpenats: vi.fn(),
    getOpenatsStatus: vi.fn(),
    loadOpenatsDatabase: vi.fn(),
    validateJobs: vi.fn(),
    verifyDiscoverySources: vi.fn(),
}))

vi.mock('@/lib/backend', () => backend)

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

const summary = {
    total_companies: 1,
    total_jobs: 1,
    jobs_persisted: 1,
    failures: 0,
    cancelled: false,
    duration_ms: 100,
}

const job: JobMarker = {
    url: 'https://example.test/jobs/engineer',
    title: 'Engineer',
    location: 'United States',
    company: 'Acme',
    ats_id: 'acme-1',
    id: 'acme-1',
    posted_at: new Date(Date.now() - 60_000).toISOString(),
    ats_type: 'greenhouse',
}

function renderRoute(route: string) {
    return render(
        <MemoryRouter initialEntries={[route]}>
            <DataProvider>
                <App />
            </DataProvider>
        </MemoryRouter>,
    )
}

beforeEach(() => {
    vi.clearAllMocks()
    eventBus.reset()
    backend.loadJobs.mockResolvedValue([])
    backend.loadWatchlists.mockResolvedValue([])
    backend.loadCompanies.mockResolvedValue([])
    backend.loadAts.mockResolvedValue([])
    backend.collectAll.mockResolvedValue(summary)
    backend.getOpenatsProgress.mockResolvedValue(null)
    backend.getOpenatsQueue.mockResolvedValue({ revision: 0, active: null, pending: [], last_finished: null })
    backend.pauseOpenatsCollection.mockResolvedValue(true)
    backend.resumeOpenatsCollection.mockResolvedValue(true)
    backend.cancelOpenatsCollection.mockResolvedValue(true)
    backend.getOpenatsStatus.mockResolvedValue({
        preview: {
            companyCount: 1,
            atsCount: 1,
            jobCount: 0,
            recentJobCount: 0,
            parquetDir: '/tmp/parquet',
            watchlists: [],
        },
        ats: { missing_ats: [], disabled_ats: [], enabled_ats: [] },
    })
})

describe('StartCollectionPage', () => {
    it.each(['/jobs', '/companies', '/watchlist', '/applied', '/saved'])(
        'loads the collection page on %s when the database has no jobs',
        async (route) => {
            renderRoute(route)

            expect(await screen.findByRole('heading', { name: 'No jobs yet' })).toBeInTheDocument()
            expect(screen.getByRole('button', { name: 'Start data collection' })).toBeInTheDocument()
        },
    )

    it('starts collection and reloads data when the button is clicked', async () => {
        backend.loadJobs.mockResolvedValueOnce([]).mockResolvedValue([job])

        renderRoute('/jobs')

        fireEvent.click(await screen.findByRole('button', { name: 'Start data collection' }))

        await waitFor(() => {
            expect(backend.collectAll).toHaveBeenCalledWith({ concurrent: false, includeDescriptions: true })
        })
        expect(await screen.findByText('Engineer')).toBeInTheDocument()
        expect(screen.queryByRole('heading', { name: 'No jobs yet' })).not.toBeInTheDocument()
    })

    it('shows a progress bar and live status values while collecting', async () => {
        let resolveCollection: (value: typeof summary) => void = () => undefined
        const pendingCollection = new Promise<typeof summary>((resolve) => {
            resolveCollection = resolve
        })
        backend.collectAll.mockReturnValueOnce(pendingCollection)
        backend.loadJobs.mockResolvedValueOnce([]).mockResolvedValue([job])

        renderRoute('/jobs')
        fireEvent.click(await screen.findByRole('button', { name: 'Start data collection' }))
        await waitFor(() => {
            expect(backend.collectAll).toHaveBeenCalled()
        })

        await act(async () => {
            eventBus.emit('openats-progress', {
                processed: 2,
                total: 100,
                jobs_collected: 5,
                jobs_persisted: 3,
                failures: 1,
                ats: 'greenhouse',
                slug: 'acme',
                done: false,
            })
        })

        const bar = await screen.findByRole('progressbar', { name: 'Collection progress' })
        expect(bar).toHaveAttribute('aria-valuenow', '2')
        expect(bar).toHaveAttribute('aria-valuemax', '100')
        expect(screen.getByText('2 / 100 companies · 2%')).toBeInTheDocument()
        expect(screen.getByText('Jobs fetched').closest('div')).toHaveTextContent('Jobs fetched5')
        expect(screen.getByText('Jobs saved').closest('div')).toHaveTextContent('Jobs saved3')
        expect(screen.getByText('Failures').closest('div')).toHaveTextContent('Failures1')
        expect(screen.getByText('greenhouse · acme')).toBeInTheDocument()

        await act(async () => {
            resolveCollection(summary)
            await pendingCollection
        })
    })

    it('loads jobs dynamically while collection is still running', async () => {
        let resolveCollection: (value: typeof summary) => void = () => undefined
        const pendingCollection = new Promise<typeof summary>((resolve) => {
            resolveCollection = resolve
        })
        backend.collectAll.mockReturnValueOnce(pendingCollection)
        backend.loadJobs.mockResolvedValueOnce([]).mockResolvedValue([job])

        renderRoute('/jobs')
        fireEvent.click(await screen.findByRole('button', { name: 'Start data collection' }))
        await waitFor(() => {
            expect(backend.collectAll).toHaveBeenCalled()
        })

        await act(async () => {
            eventBus.emit('openats-progress', {
                processed: 1,
                total: 100,
                jobs_collected: 1,
                jobs_persisted: 1,
                failures: 0,
                ats: 'greenhouse',
                slug: 'acme',
                done: false,
            })
        })

        expect(await screen.findByText('Engineer')).toBeInTheDocument()
        expect(screen.queryByRole('heading', { name: 'No jobs yet' })).not.toBeInTheDocument()
        expect(backend.loadJobs.mock.calls.length).toBeGreaterThanOrEqual(2)

        await act(async () => {
            resolveCollection(summary)
            await pendingCollection
        })
    })

    it('pauses and resumes a running collection', async () => {
        let resolveCollection: (value: typeof summary) => void = () => undefined
        const pendingCollection = new Promise<typeof summary>((resolve) => {
            resolveCollection = resolve
        })
        backend.collectAll.mockReturnValueOnce(pendingCollection)

        renderRoute('/jobs')
        fireEvent.click(await screen.findByRole('button', { name: 'Start data collection' }))
        await waitFor(() => {
            expect(backend.collectAll).toHaveBeenCalled()
        })

        const activeProgress = {
            processed: 2,
            total: 100,
            jobs_collected: 5,
            jobs_persisted: 3,
            failures: 1,
            ats: 'greenhouse',
            slug: 'acme',
            done: false,
            paused: false,
        }
        await act(async () => {
            eventBus.emit('openats-progress', activeProgress)
        })

        fireEvent.click(await screen.findByRole('button', { name: 'Pause collection' }))
        await waitFor(() => {
            expect(backend.pauseOpenatsCollection).toHaveBeenCalled()
        })

        await act(async () => {
            eventBus.emit('openats-progress', { ...activeProgress, paused: true })
        })

        const group = await screen.findByRole('group', { name: 'Collection progress' })
        expect(within(group).getByText('Collection paused')).toBeInTheDocument()
        expect(screen.getByRole('button', { name: 'Resume collection' })).toBeInTheDocument()
        expect(screen.getByRole('progressbar', { name: 'Collection progress' })).toHaveAttribute(
            'aria-valuetext',
            '2% paused',
        )

        fireEvent.click(screen.getByRole('button', { name: 'Resume collection' }))
        await waitFor(() => {
            expect(backend.resumeOpenatsCollection).toHaveBeenCalled()
        })

        await act(async () => {
            eventBus.emit('openats-progress', activeProgress)
        })

        expect(await screen.findByRole('button', { name: 'Pause collection' })).toBeInTheDocument()
        expect(within(group).getByText('Collecting jobs…')).toBeInTheDocument()

        await act(async () => {
            eventBus.emit('openats-progress', { ...activeProgress, done: true, paused: false })
            resolveCollection(summary)
            await pendingCollection
        })
    })

    it('restores an active paused collection on mount', async () => {
        backend.getOpenatsProgress.mockResolvedValue({
            processed: 4,
            total: 10,
            jobs_collected: 8,
            jobs_persisted: 4,
            failures: 0,
            ats: 'lever',
            slug: 'acme',
            done: false,
            paused: true,
        })

        renderRoute('/jobs')

        expect(await screen.findByRole('button', { name: 'Resume collection' })).toBeInTheDocument()
        const group = await screen.findByRole('group', { name: 'Collection progress' })
        expect(within(group).getByText('Collection paused')).toBeInTheDocument()
        expect(within(group).getByText('4 / 10 companies · 40%')).toBeInTheDocument()
    })

    it('keeps the Data page available with no jobs', async () => {
        renderRoute('/manifest')

        expect(await screen.findByRole('heading', { name: 'Data' })).toBeInTheDocument()
        expect(screen.queryByRole('heading', { name: 'No jobs yet' })).not.toBeInTheDocument()
    })
})
