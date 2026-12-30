import { describe, expect, it } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { CompaniesList } from '@/components/CompaniesList'
import type { CompanyWithMetadata } from '@/types'

const baseCompany: CompanyWithMetadata = {
    name: 'Acme',
    slug: 'acme',
    ats: 'greenhouse',
    url: null,
    jobCount: 2,
    hasRemoteJobs: true,
    hasSalary: true,
    hasNewJobs: false,
    latestPostedAt: '2026-12-24T12:00:00Z',
    locations: ['United States'],
    departments: ['Engineering'],
    teams: ['Platform'],
}

const companies: CompanyWithMetadata[] = [
    baseCompany,
    {
        ...baseCompany,
        name: 'Beta',
        slug: 'beta',
        jobCount: 1,
        hasRemoteJobs: false,
        hasSalary: false,
        latestPostedAt: '2025-01-01T12:00:00Z',
        locations: ['United States'],
        departments: ['Design'],
        teams: ['Brand'],
    },
    {
        ...baseCompany,
        name: 'Globex',
        slug: 'globex',
        locations: ['Germany'],
    },
]

describe('CompaniesList', () => {
    it('shows the default United States location as a visible chip', async () => {
        render(
            <MemoryRouter initialEntries={['/companies']}>
                <CompaniesList companies={companies} />
            </MemoryRouter>,
        )

        await waitFor(() => {
            expect(screen.getByRole('button', { name: 'Remove United States filter' })).toBeInTheDocument()
        })
        expect(screen.getByText('Acme')).toBeInTheDocument()
        expect(screen.getByText('Beta')).toBeInTheDocument()
        expect(screen.queryByText('Globex')).not.toBeInTheDocument()
    })

    it('stages modal changes and discards them on cancel', async () => {
        render(
            <MemoryRouter initialEntries={['/companies']}>
                <CompaniesList companies={companies} />
            </MemoryRouter>,
        )

        await waitFor(() => {
            expect(screen.getByText('Beta')).toBeInTheDocument()
        })

        fireEvent.click(screen.getByRole('button', { name: 'Filter companies' }))
        fireEvent.click(screen.getByRole('button', { name: 'Has salary' }))
        expect(screen.getByRole('button', { name: 'Show 1 company' })).toBeInTheDocument()
        fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))

        expect(screen.getByText('Beta')).toBeInTheDocument()

        fireEvent.click(screen.getByRole('button', { name: 'Filter companies' }))
        expect(screen.getByRole('button', { name: 'Has salary' })).toHaveAttribute('aria-pressed', 'false')
        fireEvent.click(screen.getByRole('button', { name: 'Has salary' }))
        fireEvent.click(screen.getByRole('button', { name: 'Show 1 company' }))

        await waitFor(() => {
            expect(screen.queryByText('Beta')).not.toBeInTheDocument()
        })
        expect(screen.getByText('Acme')).toBeInTheDocument()
    })
})
