import { describe, expect, it } from 'vitest'
import { getUpdateFreshness } from '@/utils/freshness'

const HOUR = 60 * 60 * 1000
const now = Date.parse('2026-12-29T12:00:00Z')
const ago = (ms: number) => new Date(now - ms).toISOString()

describe('getUpdateFreshness', () => {
    it('returns fresh under 24 hours', () => {
        expect(getUpdateFreshness(ago(0), now)).toBe('fresh')
        expect(getUpdateFreshness(ago(23 * HOUR), now)).toBe('fresh')
    })

    it('returns stale between 24 and 72 hours', () => {
        expect(getUpdateFreshness(ago(24 * HOUR), now)).toBe('stale')
        expect(getUpdateFreshness(ago(72 * HOUR), now)).toBe('stale')
    })

    it('returns old after 72 hours', () => {
        expect(getUpdateFreshness(ago(72 * HOUR + 1), now)).toBe('old')
        expect(getUpdateFreshness(ago(5 * 24 * HOUR), now)).toBe('old')
    })

    it('treats future timestamps as fresh', () => {
        expect(getUpdateFreshness(ago(-HOUR), now)).toBe('fresh')
    })

    it('returns old for missing or invalid timestamps', () => {
        expect(getUpdateFreshness(undefined, now)).toBe('old')
        expect(getUpdateFreshness(null, now)).toBe('old')
        expect(getUpdateFreshness('not-a-date', now)).toBe('old')
    })
})
