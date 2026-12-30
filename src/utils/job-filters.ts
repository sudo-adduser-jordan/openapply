import type { ExperienceLevel, JobMarker } from '@/types'
import { getJobDate, getJobSalaryValue } from '@/utils/format'
import { fuzzyMatch } from '@/utils/fuzzy-match'

const DAY_MS = 24 * 60 * 60 * 1000

export const HAS_SALARY_FILTER_VALUE = 1

export interface JobFilterCriteria {
    companies: string[]
    excludeCompanies: string[]
    locations: string[]
    searchText: string
    postedWithin: number | null
    remoteOnly: boolean
    minSalary: number | null
    experience: ExperienceLevel | null
    watchlistOnly: boolean
}

export interface JobFilterOptions {
    now?: number
    savedCompanyNames?: string[]
}

export interface ParsedSearch {
    age: number | null
    company: string | null
    location: string | null
    generalSearch: string
}

export function parseSearchText(searchText: string): ParsedSearch {
    if (!searchText?.trim()) {
        return { age: null, company: null, location: null, generalSearch: '' }
    }

    let remainingText = searchText
    let age: number | null = null
    let company: string | null = null
    let location: string | null = null

    const ageMatch = remainingText.match(/@age:(\d+)/i)
    if (ageMatch) {
        age = parseInt(ageMatch[1], 10)
        remainingText = remainingText.replace(/@age:\d+/gi, '').trim()
    }

    const companyMatch = remainingText.match(/@company:([^@]+?)(?=\s*@|\s*$)/i)
    if (companyMatch) {
        company = companyMatch[1].trim()
        remainingText = remainingText.replace(/@company:[^@]+?(?=\s*@|\s*$)/gi, '').trim()
    }

    const locationMatch = remainingText.match(/@location:([^@]+?)(?=\s*@|\s*$)/i)
    if (locationMatch) {
        location = locationMatch[1].trim()
        remainingText = remainingText.replace(/@location:[^@]+?(?=\s*@|\s*$)/gi, '').trim()
    }

    return {
        age,
        company: company || null,
        location: location || null,
        generalSearch: remainingText,
    }
}

function normalizeForSearch(str: string): string {
    return str.trim().toLowerCase()
}

export function filterJobs<T extends JobMarker>(jobs: T[], filters: JobFilterCriteria, options: JobFilterOptions = {}): T[] {
    const parsedSearch = parseSearchText(filters.searchText)
    const now = options.now ?? Date.now()
    const savedCompanyNames = options.savedCompanyNames ?? []
    const effectiveAge = parsedSearch.age !== null ? parsedSearch.age : filters.postedWithin

    return jobs.filter((job) => {
        if (effectiveAge !== null) {
            const postedDate = getJobDate(job)
            if (!postedDate) return false
            const timestamp = postedDate.getTime()
            if (timestamp < now - effectiveAge * DAY_MS || timestamp > now) return false
        }

        if (parsedSearch.company && !fuzzyMatch(job.company, parsedSearch.company, 0.95)) return false

        if (parsedSearch.location) {
            const locationLower = normalizeForSearch(parsedSearch.location)
            if (!normalizeForSearch(job.location).includes(locationLower)) return false
        }

        if (parsedSearch.generalSearch.trim()) {
            const terms = normalizeForSearch(parsedSearch.generalSearch).split(/\s+/).filter(Boolean)
            const titleLower = normalizeForSearch(job.title)
            const locationLower = normalizeForSearch(job.location)
            const matches = terms.every(
                (term) => titleLower.includes(term) || locationLower.includes(term) || fuzzyMatch(job.company, term, 0.75),
            )
            if (!matches) return false
        }

        if (filters.companies.length > 0 && !filters.companies.includes(job.company)) return false
        if (filters.excludeCompanies.length > 0 && filters.excludeCompanies.includes(job.company)) return false
        if (filters.locations.length > 0 && !filters.locations.some((location) => matchesLocationFilter(job, location))) return false
        if (filters.remoteOnly && !isRemoteJob(job)) return false
        if (filters.minSalary != null && getJobSalaryValue(job) < filters.minSalary) return false
        if (filters.experience && !matchesExperienceLevel(job, filters.experience)) return false
        if (filters.watchlistOnly && savedCompanyNames.length > 0 && !savedCompanyNames.includes(job.company)) return false

        return true
    })
}

export function countActiveFilters(f: JobFilterCriteria): number {
    return (
        f.companies.length +
        f.excludeCompanies.length +
        f.locations.length +
        (f.searchText.trim() ? 1 : 0) +
        (f.postedWithin != null ? 1 : 0) +
        (f.remoteOnly ? 1 : 0) +
        (f.minSalary != null ? 1 : 0) +
        (f.experience ? 1 : 0) +
        (f.watchlistOnly ? 1 : 0)
    )
}

export function matchesLocationFilter(job: { location?: string | null; country_iso?: string | null }, selectedLocation: string): boolean {
    const selected = selectedLocation.trim()
    if (!selected) return true
    const location = (job.location ?? '').trim()
    if (location === selected) return true
    if (selected.toLowerCase() === 'united states') {
        const lower = location.toLowerCase()
        if (/\bunited states\b/.test(lower)) return true
        if (/,\s*us$/.test(lower)) return true
        if ((job.country_iso ?? '').trim().toUpperCase() === 'US') return true
    }
    return false
}

export function isRemoteJob(job: { is_remote?: boolean | null; location?: string | null }): boolean {
    if (job.is_remote === true) return true
    if (job.is_remote === false) return false
    return /\bremote\b/i.test(job.location || '')
}

export function matchesExperienceLevel(job: { experience?: string | null }, level: ExperienceLevel): boolean {
    const exp = job.experience
    const y = exp
        ? (() => {
              const m = exp.match(/\d+/)
              return m ? parseInt(m[0], 10) : Infinity
          })()
        : Infinity
    if (!isFinite(y)) return false
    if (level === 'entry') return y <= 2
    if (level === 'mid') return y >= 3 && y <= 5
    return y >= 6
}
