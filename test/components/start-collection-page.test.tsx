import { beforeEach, describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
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
    cancelOpenatsCollection: vi.fn(),
    collectCompany: vi.fn(),
    dumpOpenats: vi.fn(),
    getOpenatsStatus: vi.fn(),
    loadOpenatsDatabase: vi.fn(),
    validateJobs: vi.fn(),
    verifyDiscoverySources: vi.fn(),
}))

vi.mock('@/lib/backend', () => backend)

vi.mock('@tauri-apps/api/event', () => ({
    listen: vi.fn().mockResolvedValue(() => undefined),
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
    backend.loadJobs.mockResolvedValue([])
    backend.loadWatchlists.mockResolvedValue([])
    backend.loadCompanies.mockResolvedValue([])
    backend.loadAts.mockResolvedValue([])
    backend.collectAll.mockResolvedValue(summary)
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

    it('keeps the Data page available with no jobs', async () => {
        renderRoute('/manifest')

        expect(await screen.findByRole('heading', { name: 'Data' })).toBeInTheDocument()
        expect(screen.queryByRole('heading', { name: 'No jobs yet' })).not.toBeInTheDocument()
    })
})
