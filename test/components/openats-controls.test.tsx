import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { OpenatsControls } from '@/components/OpenatsControls'
import {
    cancelOpenatsCollection,
    dropJobs,
    getOpenatsCollections,
    pauseOpenatsCollection,
    resumeOpenatsCollection,
    startOpenatsCollection,
} from '@/lib/backend'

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
    collectAll: vi.fn(),
    getOpenatsCollections: vi.fn().mockResolvedValue({ revision: 0, active: [], queued: [], last_finished: null }),
    getOpenatsProgress: vi.fn().mockResolvedValue(null),
    startOpenatsCollection: vi.fn(),
    pauseOpenatsCollection: vi.fn(),
    resumeOpenatsCollection: vi.fn(),
    dumpOpenats: vi.fn(),
    dropJobs: vi.fn(),
    getOpenatsStatus: vi.fn().mockResolvedValue({
        preview: {
            companyCount: 1,
            jobCount: 2,
            recentJobCount: 0,
            parquetDir: '/tmp/parquet',
            watchlists: [],
        },
        ats: { missing_ats: [], disabled_ats: [], enabled_ats: [] },
    }),
    loadOpenatsDatabase: vi.fn(),
    validateJobs: vi.fn(),
    verifyDiscoverySources: vi.fn(),
}))

const companies = [
    { ats: 'bamboohr', name: 'Walmart', slug: 'walmart', url: null },
    { ats: 'greenhouse', name: 'Airwallex', slug: 'airwallex', url: null },
]

describe('OpenatsControls', () => {
    afterEach(() => {
        eventBus.reset()
    })

    it('hides cancel control when no collection is running', () => {
        render(<OpenatsControls />)
        expect(screen.getByRole('heading', { name: 'Collection' })).toBeInTheDocument()
        expect(screen.queryByRole('button', { name: 'Cancel' })).not.toBeInTheDocument()
    })

    it('suggests companies while typing and only starts a selected suggestion', async () => {
        vi.mocked(startOpenatsCollection).mockResolvedValue({
            revision: 1,
            active: [
                {
                    id: 1,
                    key: 'company:walmart',
                    kind: 'company',
                    targets: ['walmart'],
                    label: 'Company: walmart',
                    paused: false,
                    progress: {
                        processed: 0,
                        total: 0,
                        jobs_collected: 0,
                        jobs_persisted: 0,
                        failures: 0,
                        done: false,
                        paused: false,
                        job_id: 1,
                    },
                },
            ],
            queued: [],
            last_finished: null,
        })
        render(<OpenatsControls companies={companies} />)
        expect(await screen.findByRole('combobox', { name: 'Company' })).toBeInTheDocument()

        const input = screen.getByRole('combobox', { name: 'Company' })
        const collectButton = screen.getByRole('button', { name: 'Collect company' })
        expect(collectButton).toBeDisabled()

        fireEvent.change(input, { target: { value: 'walm' } })
        expect(screen.getByRole('option', { name: /Walmart/ })).toBeInTheDocument()
        expect(screen.queryByRole('option', { name: /Airwallex/ })).not.toBeInTheDocument()
        expect(collectButton).toBeDisabled()

        fireEvent.click(screen.getByRole('option', { name: /Walmart/ }))
        expect(input).toHaveValue('Walmart')
        expect(collectButton).toBeEnabled()
        expect(screen.queryByRole('listbox')).not.toBeInTheDocument()

        fireEvent.click(collectButton)
        await waitFor(() => {
            expect(startOpenatsCollection).toHaveBeenCalledWith('company', ['walmart'])
        })
    })

    it('shows live progress while a collection is running', async () => {
        render(<OpenatsControls companies={companies} />)
        expect(await screen.findByRole('heading', { name: 'Collection' })).toBeInTheDocument()

        await act(async () => {
            eventBus.emit('openats-progress', {
                processed: 1,
                total: 10,
                jobs_collected: 4,
                jobs_persisted: 2,
                failures: 0,
                ats: 'bamboohr',
                slug: 'walmart',
                done: false,
            })
        })

        expect(await screen.findByRole('progressbar', { name: 'Collection progress' })).toBeInTheDocument()
        expect(screen.getByText('1 / 10 companies · 10%')).toBeInTheDocument()
        expect(screen.getByText('Jobs saved').closest('div')).toHaveTextContent('Jobs saved2')

        await act(async () => {
            eventBus.emit('openats-progress', {
                processed: 10,
                total: 10,
                jobs_collected: 4,
                jobs_persisted: 2,
                failures: 0,
                done: true,
            })
        })

        await waitFor(() => {
            expect(screen.queryByRole('progressbar', { name: 'Collection progress' })).not.toBeInTheDocument()
        })
    })

    it('pauses and resumes a running collection', async () => {
        vi.mocked(pauseOpenatsCollection).mockResolvedValue(true)
        vi.mocked(resumeOpenatsCollection).mockResolvedValue(true)
        render(<OpenatsControls companies={companies} />)
        expect(await screen.findByRole('heading', { name: 'Collection' })).toBeInTheDocument()

        const activeProgress = {
            processed: 1,
            total: 10,
            jobs_collected: 4,
            jobs_persisted: 2,
            failures: 0,
            ats: 'bamboohr',
            slug: 'walmart',
            done: false,
            paused: false,
        }
        await act(async () => {
            eventBus.emit('openats-progress', activeProgress)
        })

        fireEvent.click(await screen.findByRole('button', { name: 'Pause collection' }))
        await waitFor(() => {
            expect(pauseOpenatsCollection).toHaveBeenCalled()
        })

        await act(async () => {
            eventBus.emit('openats-progress', { ...activeProgress, paused: true })
        })

        const group = await screen.findByRole('group', { name: 'Collection progress' })
        expect(within(group).getByText('Collection paused')).toBeInTheDocument()
        expect(screen.getByRole('button', { name: 'Resume collection' })).toBeInTheDocument()
        expect(screen.getByRole('progressbar', { name: 'Collection progress' })).toHaveAttribute(
            'aria-valuetext',
            '10% paused',
        )
        expect(screen.getByRole('button', { name: 'Cancel' })).toBeEnabled()

        fireEvent.click(screen.getByRole('button', { name: 'Resume collection' }))
        await waitFor(() => {
            expect(resumeOpenatsCollection).toHaveBeenCalled()
        })

        await act(async () => {
            eventBus.emit('openats-progress', activeProgress)
        })

        expect(await screen.findByRole('button', { name: 'Pause collection' })).toBeInTheDocument()
        expect(within(group).getByText('Collecting jobs…')).toBeInTheDocument()

        await act(async () => {
            eventBus.emit('openats-progress', { ...activeProgress, done: true, paused: false })
        })

        await waitFor(() => {
            expect(screen.queryByRole('progressbar', { name: 'Collection progress' })).not.toBeInTheDocument()
        })
    })

    it('searches and selects watchlists before starting a collection', async () => {
        const watchlists = [
            {
                id: '500',
                name: '500',
                description: 'Fortune 500 companies',
                source: 'watchlists/500.parquet',
                companies: [{ name: 'Walmart', slug: 'walmart', ats: 'bamboohr' }],
                totalJobs: 1,
            },
            {
                id: '1000',
                name: '1000',
                description: 'Canada companies',
                source: 'watchlists/1000.parquet',
                companies: [{ name: 'Shopify', slug: 'shopify', ats: 'greenhouse' }],
                totalJobs: 1,
            },
        ]
        vi.mocked(startOpenatsCollection).mockResolvedValue({
            revision: 1,
            active: [
                {
                    id: 1,
                    key: 'watchlist:1000',
                    kind: 'watchlist',
                    targets: ['1000'],
                    label: 'Watchlist: 1000',
                    paused: false,
                    progress: {
                        processed: 0,
                        total: 0,
                        jobs_collected: 0,
                        jobs_persisted: 0,
                        failures: 0,
                        done: false,
                        paused: false,
                        job_id: 1,
                    },
                },
            ],
            queued: [],
            last_finished: null,
        })
        render(<OpenatsControls companies={companies} watchlists={watchlists} />)
        expect(await screen.findByRole('combobox', { name: 'Watchlist' })).toBeInTheDocument()

        const input = screen.getByRole('combobox', { name: 'Watchlist' })
        const addButton = screen.getByRole('button', { name: 'Collect watchlist' })
        expect(addButton).toBeDisabled()

        fireEvent.change(input, { target: { value: 'canada' } })
        expect(screen.getByRole('option', { name: /1000/ })).toBeInTheDocument()
        expect(screen.queryByRole('option', { name: /^500/ })).not.toBeInTheDocument()
        expect(addButton).toBeDisabled()

        fireEvent.click(screen.getByRole('option', { name: /1000/ }))
        expect(input).toHaveValue('1000')
        expect(addButton).toBeEnabled()
        expect(screen.queryByRole('listbox')).not.toBeInTheDocument()

        fireEvent.click(addButton)
        await waitFor(() => {
            expect(startOpenatsCollection).toHaveBeenCalledWith('watchlist', ['1000'])
        })
        expect(await screen.findByText('Watchlist: 1000')).toBeInTheDocument()
    })

    it('queues another collection while one is active', async () => {
        const activeJob = {
            id: 1,
            key: 'watchlist:500',
            kind: 'watchlist',
            targets: ['500'],
            label: 'Watchlist: 500',
            paused: false,
            progress: {
                processed: 0,
                total: 0,
                jobs_collected: 0,
                jobs_persisted: 0,
                failures: 0,
                done: false,
                paused: false,
                job_id: 1,
            },
        }
        const newJob = {
            id: 2,
            key: 'company:walmart',
            kind: 'company',
            targets: ['walmart'],
            label: 'Company: walmart',
        }
        vi.mocked(getOpenatsCollections).mockResolvedValue({
            revision: 2,
            active: [activeJob],
            queued: [],
            last_finished: null,
        })
        vi.mocked(startOpenatsCollection).mockResolvedValue({
            revision: 3,
            active: [activeJob],
            queued: [newJob],
            last_finished: null,
        })
        const watchlists = [
            {
                id: '500',
                name: '500',
                description: 'Fortune 500 companies',
                source: 'watchlists/500.parquet',
                companies: [{ name: 'Walmart', slug: 'walmart', ats: 'bamboohr' }],
                totalJobs: 1,
            },
        ]
        render(<OpenatsControls companies={companies} watchlists={watchlists} />)
        expect(await screen.findByText('Watchlist: 500')).toBeInTheDocument()
        expect(screen.getByRole('button', { name: 'Validate jobs' })).toBeEnabled()
        expect(screen.getByRole('button', { name: 'Collect all' })).toBeEnabled()

        const watchlistInput = screen.getByRole('combobox', { name: 'Watchlist' })
        fireEvent.change(watchlistInput, { target: { value: '500' } })
        fireEvent.click(screen.getByRole('option', { name: /500/ }))
        const watchlistButton = screen.getByRole('button', { name: 'Collect watchlist' })
        expect(watchlistButton).toBeDisabled()
        expect(watchlistButton).toHaveAttribute(
            'title',
            'Watchlist is already running',
        )

        const companyInput = screen.getByRole('combobox', { name: 'Company' })
        fireEvent.change(companyInput, { target: { value: 'walm' } })
        fireEvent.click(screen.getByRole('option', { name: /Walmart/ }))
        fireEvent.click(screen.getByRole('button', { name: 'Collect company' }))
        await waitFor(() => {
            expect(startOpenatsCollection).toHaveBeenCalledWith('company', ['walmart'])
        })
        expect(await screen.findByText('Company: walmart')).toBeInTheDocument()
    })

    it('shows one running collection and the remaining jobs in the queue', async () => {
        const allJob = {
            id: 1,
            key: 'all',
            kind: 'all',
            targets: [],
            label: 'All companies',
            paused: false,
            progress: {
                processed: 1,
                total: 10,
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
        }
        vi.mocked(getOpenatsCollections).mockResolvedValue({
            revision: 4,
            active: [allJob],
            queued: [watchlistJob],
            last_finished: null,
        })
        render(<OpenatsControls companies={companies} />)
        expect(await screen.findByText('All companies')).toBeInTheDocument()
        expect(screen.getByText('Running collection')).toBeInTheDocument()
        expect(screen.getByText('1 running')).toBeInTheDocument()
        expect(screen.getByText('Queued collections')).toBeInTheDocument()
        expect(screen.getByText('1 queued')).toBeInTheDocument()
        expect(screen.getByText('1.')).toBeInTheDocument()
        expect(screen.getByText('Watchlist: 1000')).toBeInTheDocument()

        await act(async () => {
            eventBus.emit('openats-progress', {
                processed: 3,
                total: 10,
                jobs_collected: 6,
                jobs_persisted: 6,
                failures: 0,
                done: false,
                paused: false,
                job_id: 1,
            })
        })

        expect(await screen.findByText('3 / 10 companies · 30%')).toBeInTheDocument()

        vi.mocked(cancelOpenatsCollection).mockResolvedValue(true)
        fireEvent.click(screen.getByRole('button', { name: 'Remove Watchlist: 1000 from queue' }))
        await waitFor(() => {
            expect(cancelOpenatsCollection).toHaveBeenCalledWith(2)
        })
    })

    it('confirms before dropping jobs and refreshes data afterwards', async () => {
        const onDataChanged = vi.fn()
        vi.mocked(dropJobs).mockResolvedValue(3)
        render(<OpenatsControls companies={companies} onDataChanged={onDataChanged} />)

        fireEvent.click(screen.getByRole('button', { name: 'Drop jobs' }))
        let dialog = screen.getByRole('dialog', {
            name: 'Drop all jobs? This deletes every collected job from the database.',
        })
        expect(dialog).toHaveAttribute('open')
        expect(dropJobs).not.toHaveBeenCalled()

        fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }))
        expect(dialog).not.toHaveAttribute('open')
        expect(dropJobs).not.toHaveBeenCalled()

        fireEvent.click(screen.getByRole('button', { name: 'Drop jobs' }))
        dialog = screen.getByRole('dialog', {
            name: 'Drop all jobs? This deletes every collected job from the database.',
        })
        fireEvent.click(within(dialog).getByRole('button', { name: 'Drop jobs' }))

        await waitFor(() => {
            expect(dropJobs).toHaveBeenCalledTimes(1)
        })
        expect(onDataChanged).toHaveBeenCalledTimes(1)
        expect(await screen.findByText('Dropped 3 jobs')).toBeInTheDocument()
    })

    it('clears the selection when the company input changes', () => {
        render(<OpenatsControls companies={companies} />)
        const input = screen.getByRole('combobox', { name: 'Company' })
        const collectButton = screen.getByRole('button', { name: 'Collect company' })

        fireEvent.change(input, { target: { value: 'Walmart' } })
        fireEvent.click(screen.getByRole('option', { name: /Walmart/ }))
        expect(collectButton).toBeEnabled()

        fireEvent.change(input, { target: { value: 'Walmart ' } })
        expect(collectButton).toBeDisabled()
    })
})
