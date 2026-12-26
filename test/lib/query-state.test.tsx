import { useState } from 'react'
import { describe, it, expect } from 'vitest'
import { fireEvent, render, screen } from '@testing-library/react'
import { MemoryRouter, useLocation } from 'react-router'
import { parseAsArrayOf, parseAsBoolean, parseAsInteger, parseAsString, useQueryState } from '@/lib/query-state'

const COMPANIES_PARSER = parseAsArrayOf(parseAsString)

function Probe() {
    const location = useLocation()
    const [companies, setCompanies] = useQueryState('companies', COMPANIES_PARSER)
    const [remote, setRemote] = useQueryState('remote', parseAsBoolean)
    const [page, setPage] = useQueryState('page', parseAsInteger.withDefault(1))

    return (
        <div>
            <output data-testid='companies'>{companies.join('|')}</output>
            <output data-testid='remote'>{String(remote)}</output>
            <output data-testid='page'>{page}</output>
            <output data-testid='search'>{location.search}</output>
            <button type='button' onClick={() => setCompanies((previous) => [...previous, 'NewCo'])}>
                add company
            </button>
            <button type='button' onClick={() => setRemote(false)}>
                office only
            </button>
            <button type='button' onClick={() => setPage(1)}>
                first page
            </button>
        </div>
    )
}

function StabilityProbe({ onRender }: { onRender: (companies: string[], setter: unknown) => void }) {
    const [companies, setCompanies] = useQueryState('companies', COMPANIES_PARSER)
    const [, setTick] = useState(0)
    onRender(companies, setCompanies)

    return (
        <button type='button' onClick={() => setTick((value) => value + 1)}>
            rerender
        </button>
    )
}

describe('useQueryState', () => {
    it('parses typed query values', () => {
        render(
            <MemoryRouter initialEntries={['/jobs?companies=Acme,Globex&remote=true&page=3']}>
                <Probe />
            </MemoryRouter>,
        )
        expect(screen.getByTestId('companies')).toHaveTextContent('Acme|Globex')
        expect(screen.getByTestId('remote')).toHaveTextContent('true')
        expect(screen.getByTestId('page')).toHaveTextContent('3')
    })

    it('uses defaults when params are absent', () => {
        render(
            <MemoryRouter initialEntries={['/jobs']}>
                <Probe />
            </MemoryRouter>,
        )
        expect(screen.getByTestId('companies')).toHaveTextContent('')
        expect(screen.getByTestId('remote')).toHaveTextContent('false')
        expect(screen.getByTestId('page')).toHaveTextContent('1')
    })

    it('updates array params functionally and clears defaults', () => {
        render(
            <MemoryRouter initialEntries={['/jobs?companies=Acme']}>
                <Probe />
            </MemoryRouter>,
        )
        fireEvent.click(screen.getByRole('button', { name: 'add company' }))
        expect(screen.getByTestId('companies')).toHaveTextContent('Acme|NewCo')
        expect(screen.getByTestId('search')).toHaveTextContent('companies=Acme%2CNewCo')

        fireEvent.click(screen.getByRole('button', { name: 'office only' }))
        expect(screen.getByTestId('search')).not.toHaveTextContent('remote')
        fireEvent.click(screen.getByRole('button', { name: 'first page' }))
        expect(screen.getByTestId('page')).toHaveTextContent('1')
    })

    it('keeps parsed arrays and setters stable across rerenders', () => {
        const renders: { companies: string[]; setter: unknown }[] = []
        render(
            <MemoryRouter initialEntries={['/jobs?companies=Acme,Globex']}>
                <StabilityProbe onRender={(companies, setter) => renders.push({ companies, setter })} />
            </MemoryRouter>,
        )
        const initial = renders.at(-1)

        fireEvent.click(screen.getByRole('button', { name: 'rerender' }))
        const next = renders.at(-1)

        expect(next?.companies).toBe(initial?.companies)
        expect(next?.setter).toBe(initial?.setter)
    })
})
