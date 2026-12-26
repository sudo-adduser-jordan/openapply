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
})
