import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { FreshnessDot } from '@/components/FreshnessDot'

const HOUR = 60 * 60 * 1000
const now = Date.parse('2026-12-29T12:00:00Z')
const ago = (ms: number) => new Date(now - ms).toISOString()

describe('FreshnessDot', () => {
    afterEach(() => {
        cleanup()
        vi.useRealTimers()
    })

    it.each([
        ['fresh', 2 * HOUR, 'var(--c-emerald)'],
        ['stale', 30 * HOUR, 'var(--c-amber)'],
        ['old', 4 * 24 * HOUR, 'var(--c-rose)'],
    ])('renders %s dot with the matching color', (freshness, age, color) => {
        vi.useFakeTimers()
        vi.setSystemTime(now)
        const { container } = render(<FreshnessDot iso={ago(age)} />)
        const dot = container.querySelector(`[data-freshness="${freshness}"]`)
        expect(dot).toBeInTheDocument()
        expect(dot?.getAttribute('style')).toContain(color)
    })

    it.each([undefined, 'not-a-date'])('renders a red dot for missing or invalid timestamp %s', (iso) => {
        vi.useFakeTimers()
        vi.setSystemTime(now)
        const { container } = render(<FreshnessDot iso={iso} />)
        const dot = container.querySelector('[data-freshness="old"]')
        expect(dot).toBeInTheDocument()
        expect(dot?.getAttribute('style')).toContain('var(--c-rose)')
    })
})
