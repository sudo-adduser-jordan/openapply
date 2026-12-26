import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { OpenatsControls } from '@/components/OpenatsControls'
import { collectCompany } from '@/lib/backend'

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
    collectCompany: vi.fn(),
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

const companies = [
    { ats: 'bamboohr', name: 'Walmart', slug: 'walmart', url: null },
    { ats: 'greenhouse', name: 'Airwallex', slug: 'airwallex', url: null },
]

describe('OpenatsControls', () => {
    afterEach(() => {
        eventBus.reset()
    })

    it('renders status when atsCount is absent from an older backend', async () => {
        render(<OpenatsControls />)
        expect(await screen.findByText(/1 companies · 0 ats · 2 jobs/)).toBeInTheDocument()
    })

    it('suggests companies while typing and only collects a selected suggestion', async () => {
        vi.mocked(collectCompany).mockResolvedValue({
            total_companies: 1,
            total_jobs: 1,
            jobs_persisted: 1,
            failures: 0,
            cancelled: false,
            duration_ms: 100,
        })
        render(<OpenatsControls companies={companies} />)
        expect(await screen.findByText(/1 companies · 0 ats · 2 jobs/)).toBeInTheDocument()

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
            expect(collectCompany).toHaveBeenCalledWith(['walmart'], { concurrent: false })
        })
    })

    it('shows live progress while a collection is running', async () => {
        render(<OpenatsControls companies={companies} />)
        expect(await screen.findByText(/1 companies · 0 ats · 2 jobs/)).toBeInTheDocument()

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
        expect(screen.getByText('Jobs fetched').closest('div')).toHaveTextContent('Jobs fetched4')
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
