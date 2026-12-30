import { describe, expect, it } from 'vitest'
import { computeCompanyAtsCards, computeManifest } from '@/utils/client-manifest'

describe('client manifest', () => {
    it('reports initialized companies and ats without jobs', () => {
        const companies = [
            { ats: 'greenhouse', name: 'Acme', slug: 'acme', url: '' },
            { ats: 'greenhouse', name: 'Globex', slug: 'globex', url: '' },
            { ats: 'lever', name: 'Initech', slug: 'initech', url: '' },
        ]
        const ats = [
            { ats: 'greenhouse', name: 'greenhouse', slug: 'greenhouse', url: '' },
            { ats: 'lever', name: 'lever', slug: 'lever', url: '' },
        ]

        const manifest = computeManifest([], 3, companies, ats)
        expect(manifest.stats).toMatchObject({
            total_jobs: 0,
            total_companies: 3,
            ats_count: 2,
        })
        expect(manifest.companies.rows).toBe(3)
        expect(manifest.ats.rows).toBe(2)
        expect(manifest.watchlist.rows).toBe(3)

        const cards = computeCompanyAtsCards([], companies)
        expect(cards.map((card) => [card.name, card.rows])).toEqual([
            ['greenhouse', 2],
            ['lever', 1],
        ])
    })

    it('uses the latest valid fetched_at as updated_at', () => {
        const base = {
            url: 'https://example.test/job',
            title: 'Engineer',
            location: 'Remote',
            company: 'Acme',
            ats_id: '1',
            id: '1',
        }
        const jobs = [
            { ...base, fetched_at: '2026-12-28T10:00:00Z' },
            { ...base, fetched_at: '2026-12-29T09:00:00Z' },
            { ...base, fetched_at: 'not-a-date' },
            { ...base, fetched_at: undefined },
        ]

        const manifest = computeManifest(jobs, 0)
        expect(manifest.updated_at).toBe('2026-12-29T09:00:00.000Z')
        expect(manifest.stats.updated_at).toBe('2026-12-29T09:00:00.000Z')
    })
})
