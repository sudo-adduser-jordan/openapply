import { describe, expect, it, vi } from 'vitest'
import { render, screen } from '@testing-library/react'
import { OpenatsControls } from '@/components/OpenatsControls'

vi.mock('@tauri-apps/api/event', () => ({
    listen: vi.fn().mockResolvedValue(() => undefined),
}))

vi.mock('@/lib/backend', () => ({
    cancelOpenatsCollection: vi.fn(),
    collectAll: vi.fn(),
    collectCompany: vi.fn(),
    discoverCompanies: vi.fn(),
    dumpOpenats: vi.fn(),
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

describe('OpenatsControls', () => {
    it('renders status when atsCount is absent from an older backend', async () => {
        render(<OpenatsControls />)
        expect(await screen.findByText(/1 companies · 0 ats · 2 jobs/)).toBeInTheDocument()
    })
})
