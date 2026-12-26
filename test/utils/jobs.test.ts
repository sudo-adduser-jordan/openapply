import { describe, expect, it } from 'vitest'
import type { JobMarker } from '@/types'
import { filterJobs, selectRecentJobs } from '@/utils/jobs'

function job(overrides: Partial<JobMarker>): JobMarker {
    return {
        url: 'https://example.test/job',
        title: 'Engineer',
        location: 'Remote',
        company: 'Acme',
        ats_id: 'job-1',
        id: 'job-1',
        posted_at: '2026-01-01T00:00:00Z',
        ats_type: 'greenhouse',
        is_remote: true,
        ...overrides,
    }
}

describe('selectRecentJobs', () => {
    const now = Date.parse('2026-01-10T00:00:00Z')

    it('filters invalid and future dates and applies the limit', () => {
        const jobs = [
            job({ id: 'old', posted_at: '2026-01-01T00:00:00Z' }),
            job({ id: 'future', posted_at: '2026-02-01T00:00:00Z' }),
            job({ id: 'missing', posted_at: null }),
            job({ id: 'invalid', posted_at: 'not-a-date' }),
            job({ id: 'newer', posted_at: '2026-01-09T00:00:00Z' }),
        ]

        expect(selectRecentJobs(jobs, now).map((item) => item.id)).toEqual(['old', 'newer'])
        expect(selectRecentJobs(jobs, now, 1).map((item) => item.id)).toEqual(['old'])
    })
})

describe('filterJobs', () => {
    const jobs = [
        job({ id: 'a', company: 'Acme', title: 'Backend Engineer', location: 'Berlin', is_remote: false }),
        job({ id: 'b', company: 'Globex', title: 'Frontend Engineer', location: 'Remote', is_remote: false }),
        job({ id: 'c', company: 'Acme', title: 'Designer', location: 'Remote', is_remote: true }),
    ]

    it('filters by company, title search, and pagination', () => {
        expect(filterJobs(jobs, { company: 'Acme' }).jobs.map((item) => item.id)).toEqual(['a', 'c'])
        expect(filterJobs(jobs, { search: 'engineer' }).jobs.map((item) => item.id)).toEqual(['a', 'b'])

        const page = filterJobs(jobs, { page: 2, limit: 2 })
        expect(page.total).toBe(3)
        expect(page.jobs.map((item) => item.id)).toEqual(['c'])
    })

    it('treats Remote locations as remote when filtering remote jobs', () => {
        expect(filterJobs(jobs, { isRemote: true }).jobs.map((item) => item.id)).toEqual(['b', 'c'])
        expect(filterJobs(jobs, { isRemote: false }).jobs.map((item) => item.id)).toEqual(['a', 'b'])
    })
})
