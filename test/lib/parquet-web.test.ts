import { describe, expect, it } from 'vitest'
import { rowsToAtsRows, rowsToJobs, rowsToTableRows, rowsToWatchlistCategory } from '@/lib/parquet-web'

describe('parquet-web row conversion', () => {
    it('converts jobs_recent rows to job markers', () => {
        const jobs = rowsToJobs([
            {
                url: 'https://example.test/job',
                title: 'Engineer',
                location: 'Remote',
                company: 'Acme',
                ats_id: 'abc',
                ats_type: 'greenhouse',
                posted_at: '2026-01-01T00:00:00Z',
                is_remote: true,
                salary_min: 100000,
                salary_max: 150000,
                fetched_at: '2026-01-01T01:00:00Z',
            },
        ])

        expect(jobs).toHaveLength(1)
        expect(jobs[0]).toMatchObject({
            id: 'abc',
            title: 'Engineer',
            company: 'Acme',
            ats_type: 'greenhouse',
            is_remote: true,
            salary_min: 100000,
            salary_max: 150000,
            fetched_at: '2026-01-01T01:00:00Z',
        })
    })

    it('deduplicates watchlist companies and keeps the source metadata', () => {
        const category = rowsToWatchlistCategory(
            [
                {
                    name: 'Acme',
                    company_slug: 'acme/greenhouse',
                    ats_type: 'greenhouse',
                },
                {
                    name: 'Acme',
                    company_slug: 'acme/greenhouse',
                    ats_type: 'greenhouse',
                },
                { name: 'Globex', ats_id: 'globex/lever', ats: 'lever' },
            ],
            {
                id: '500',
                name: '500',
                description: 'Top 500 companies',
                file: 'watchlists/500.parquet',
            },
        )

        expect(category.companies).toEqual([
            { name: 'Acme', slug: 'acme', ats: 'greenhouse' },
            { name: 'Globex', slug: 'globex', ats: 'lever' },
        ])
        expect(category.totalJobs).toBe(3)
        expect(category.source).toBe('watchlists/500.parquet')
    })

    it('normalizes generic table rows', () => {
        expect(rowsToTableRows([{ ats: 'greenhouse', name: 'Greenhouse', missing: null }])).toEqual([
            { ats: 'greenhouse', name: 'Greenhouse', missing: null },
        ])
    })

    it('derives ats rows from company rows', () => {
        expect(rowsToAtsRows([{ ats: 'lever' }, { ats: 'greenhouse' }, { ats: 'lever' }, { ats: '' }])).toEqual([
            { ats: 'greenhouse', name: 'greenhouse', slug: 'greenhouse', url: '', raw: null },
            { ats: 'lever', name: 'lever', slug: 'lever', url: '', raw: null },
        ])
    })
})
