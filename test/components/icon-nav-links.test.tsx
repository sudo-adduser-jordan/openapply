import { describe, expect, it } from 'vitest'
import { render, screen } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { IconNavLinks, MOBILE_NAV_ITEMS } from '@/components/IconNavLinks'

describe('IconNavLinks', () => {
    it('removes Applications and Saved from the main navigation', () => {
        render(
            <MemoryRouter>
                <IconNavLinks />
            </MemoryRouter>,
        )

        expect(screen.getByRole('link', { name: 'Jobs' })).toBeInTheDocument()
        expect(screen.getByRole('link', { name: 'Companies' })).toBeInTheDocument()
        expect(screen.getByRole('link', { name: 'Watchlists' })).toBeInTheDocument()
        expect(screen.queryByRole('link', { name: 'Applications' })).not.toBeInTheDocument()
        expect(screen.queryByRole('link', { name: 'Saved' })).not.toBeInTheDocument()
    })

    it('keeps Data on mobile without Applications or Saved', () => {
        expect(MOBILE_NAV_ITEMS.map((item) => item.label)).toEqual(['Jobs', 'Companies', 'Watchlists', 'Data'])
    })
})
