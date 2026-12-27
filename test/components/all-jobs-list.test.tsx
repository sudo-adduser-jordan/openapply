import { useEffect } from 'react'
import { describe, expect, it } from 'vitest'
import { render, screen } from '@testing-library/react'
import { MemoryRouter, useLocation } from 'react-router'
import { AllJobsList } from '@/components/AllJobsList'
import type { JobMarker } from '@/types'

const jobs: JobMarker[] = [
    {
        url: 'https://example.test/jobs/engineer',
        title: 'Engineer',
        location: 'United States',
        company: 'Acme',
        ats_id: 'acme-1',
        id: 'acme-1',
        posted_at: '2026-12-24T12:00:00Z',
        ats_type: 'greenhouse',
    },
    {
        url: 'https://example.test/jobs/designer',
        title: 'Designer',
        location: 'Germany',
        company: 'Globex',
        ats_id: 'globex-1',
        id: 'globex-1',
        posted_at: '2026-12-24T12:00:00Z',
        ats_type: 'lever',
    },
    {
        url: 'https://example.test/jobs/analyst',
        title: 'Analyst',
        location: 'Newark, NJ, us',
        company: 'Initech',
        ats_id: 'initech-1',
        id: 'initech-1',
        posted_at: '2026-12-24T12:00:00Z',
        ats_type: 'smartrecruiters',
    },
]

describe('AllJobsList', () => {
    it('settles the default location filter without repeated navigation', () => {
        let locationChanges = 0

        function LocationSpy() {
            const location = useLocation()
            useEffect(() => {
                locationChanges += 1
            }, [location.key])
            return null
        }

        render(
            <MemoryRouter initialEntries={['/jobs']}>
                <LocationSpy />
                <AllJobsList jobs={jobs} now={Date.parse('2026-12-25T12:00:00Z')} />
            </MemoryRouter>,
        )

        expect(screen.getByText('Engineer')).toBeInTheDocument()
        expect(screen.getByText('Analyst')).toBeInTheDocument()
        expect(screen.queryByText('Designer')).not.toBeInTheDocument()
        expect(screen.getByRole('button', { name: 'Remove 📍 United States filter' })).toBeInTheDocument()
        expect(locationChanges).toBe(2)
    })

    it('links job locations to a location pill filter', () => {
        render(
            <MemoryRouter initialEntries={['/jobs?locations=Germany']}>
                <AllJobsList jobs={jobs} now={Date.parse('2026-12-25T12:00:00Z')} />
            </MemoryRouter>,
        )

        expect(screen.getByRole('link', { name: 'Germany' })).toHaveAttribute('href', '/jobs?locations=Germany')
        expect(screen.getByRole('button', { name: 'Remove 📍 Germany filter' })).toBeInTheDocument()
        expect(screen.getByText('Designer')).toBeInTheDocument()
        expect(screen.queryByText('Engineer')).not.toBeInTheDocument()
    })
})
