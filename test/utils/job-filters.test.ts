import { describe, it, expect } from 'vitest'
import { filterJobs, isRemoteJob, matchesExperienceLevel, matchesLocationFilter } from '@/utils/job-filters'
import { EMPTY_FILTERS, countActiveFilters } from '@/components/FilterDialog'
import type { JobMarker } from '@/types'

const baseJob: JobMarker = {
    url: '',
    title: '',
    location: '',
    company: '',
    ats_id: '',
    id: '',
    lat: 0,
    lon: 0,
}

describe('isRemoteJob', () => {
    it('returns true for "Remote"', () => {
        expect(isRemoteJob({ location: 'Remote' })).toBe(true)
    })

    it('returns true for "Remote - US"', () => {
        expect(isRemoteJob({ location: 'Remote - US' })).toBe(true)
    })

    it('returns true for "San Francisco, CA (Remote)"', () => {
        expect(isRemoteJob({ location: 'San Francisco, CA (Remote)' })).toBe(true)
    })

    it('returns false for "San Francisco, CA"', () => {
        expect(isRemoteJob({ location: 'San Francisco, CA' })).toBe(false)
    })

    it('returns false for null/undefined location', () => {
        expect(isRemoteJob({ location: null })).toBe(false)
        expect(isRemoteJob({ location: undefined })).toBe(false)
    })

    it('is case insensitive', () => {
        expect(isRemoteJob({ location: 'remote' })).toBe(true)
        expect(isRemoteJob({ location: 'REMOTE' })).toBe(true)
    })
})

describe('matchesExperienceLevel', () => {
    it('returns false when no experience data', () => {
        expect(matchesExperienceLevel(baseJob, 'entry')).toBe(false)
    })

    it('matches entry level (<=2 years)', () => {
        expect(matchesExperienceLevel({ ...baseJob, experience: '0-2 years' }, 'entry')).toBe(true)
        expect(matchesExperienceLevel({ ...baseJob, experience: '2 years' }, 'entry')).toBe(true)
        expect(matchesExperienceLevel({ ...baseJob, experience: '3 years' }, 'entry')).toBe(false)
    })

    it('matches mid level (3-5 years)', () => {
        expect(matchesExperienceLevel({ ...baseJob, experience: '3-5 years' }, 'mid')).toBe(true)
        expect(matchesExperienceLevel({ ...baseJob, experience: '2 years' }, 'mid')).toBe(false)
        expect(matchesExperienceLevel({ ...baseJob, experience: '6 years' }, 'mid')).toBe(false)
    })

    it('matches senior level (>=6 years)', () => {
        expect(matchesExperienceLevel({ ...baseJob, experience: '6-10 years' }, 'senior')).toBe(true)
        expect(matchesExperienceLevel({ ...baseJob, experience: '5 years' }, 'senior')).toBe(false)
    })
})

describe('countActiveFilters', () => {
    it('returns 0 for empty filters', () => {
        expect(countActiveFilters(EMPTY_FILTERS)).toBe(0)
    })

    it('counts companies', () => {
        expect(countActiveFilters({ ...EMPTY_FILTERS, companies: ['Google', 'Meta'] })).toBe(2)
    })

    it('counts excludeCompanies', () => {
        expect(countActiveFilters({ ...EMPTY_FILTERS, excludeCompanies: ['Amazon'] })).toBe(1)
    })

    it('counts locations', () => {
        expect(countActiveFilters({ ...EMPTY_FILTERS, locations: ['Remote'] })).toBe(1)
    })

    it('counts search text', () => {
        expect(countActiveFilters({ ...EMPTY_FILTERS, searchText: 'engineer' })).toBe(1)
    })

    it('counts postedWithin', () => {
        expect(countActiveFilters({ ...EMPTY_FILTERS, postedWithin: 7 })).toBe(1)
    })

    it('counts remoteOnly', () => {
        expect(countActiveFilters({ ...EMPTY_FILTERS, remoteOnly: true })).toBe(1)
    })

    it('counts minSalary', () => {
        expect(countActiveFilters({ ...EMPTY_FILTERS, minSalary: 100000 })).toBe(1)
    })

    it('counts experience', () => {
        expect(countActiveFilters({ ...EMPTY_FILTERS, experience: 'senior' })).toBe(1)
    })

    it('counts multiple active filters', () => {
        const filters = {
            ...EMPTY_FILTERS,
            companies: ['Google'],
            remoteOnly: true,
            minSalary: 100000,
        }
        expect(countActiveFilters(filters)).toBe(3)
    })
})

describe('filterJobs', () => {
    const jobs: JobMarker[] = [
        {
            ...baseJob,
            title: 'Senior Engineer',
            company: 'Acme',
            location: 'United States',
            posted_at: '2026-12-24T12:00:00Z',
            salary_min: 150000,
            salary_max: 180000,
        },
        {
            ...baseJob,
            title: 'Designer',
            company: 'Globex',
            location: 'Germany',
            posted_at: '2026-11-01T12:00:00Z',
            salary_summary: '$90,000-$110,000',
        },
    ]
    const now = Date.parse('2026-12-25T12:00:00Z')

    it('uses structured salary fields when salary_summary is missing', () => {
        const matches = filterJobs(jobs, { ...EMPTY_FILTERS, minSalary: 100000 }, { now })
        expect(matches.map((job) => job.company)).toEqual(['Acme'])
    })

    it('applies the posted-within filter against the supplied clock', () => {
        const matches = filterJobs(jobs, { ...EMPTY_FILTERS, postedWithin: 7 }, { now })
        expect(matches.map((job) => job.company)).toEqual(['Acme'])
    })

    it('applies watchlist filtering to the preview and result set', () => {
        const matches = filterJobs(jobs, { ...EMPTY_FILTERS, watchlistOnly: true }, { now, savedCompanyNames: ['Globex'] })
        expect(matches.map((job) => job.company)).toEqual(['Globex'])
    })

    it('supports @company search syntax with fuzzy company matching', () => {
        const matches = filterJobs(jobs, { ...EMPTY_FILTERS, searchText: '@company:Acme' }, { now })
        expect(matches.map((job) => job.company)).toEqual(['Acme'])
    })
})

describe('matchesLocationFilter', () => {
    it('matches US locations with state suffixes and country codes', () => {
        expect(matchesLocationFilter({ location: 'Newark, NJ, us' }, 'United States')).toBe(true)
        expect(matchesLocationFilter({ location: 'United States' }, 'United States')).toBe(true)
        expect(matchesLocationFilter({ location: 'Remote', country_iso: 'US' }, 'United States')).toBe(true)
    })

    it('does not match non-US locations for the US filter', () => {
        expect(matchesLocationFilter({ location: 'London, England, gb' }, 'United States')).toBe(false)
        expect(matchesLocationFilter({ location: 'Toronto, ON, ca' }, 'United States')).toBe(false)
    })

    it('matches exact locations and clears on empty selection', () => {
        expect(matchesLocationFilter({ location: 'Berlin' }, 'Berlin')).toBe(true)
        expect(matchesLocationFilter({ location: 'Berlin' }, '')).toBe(true)
    })
})
