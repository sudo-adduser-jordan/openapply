'use client'

import { useState, useMemo, useEffect, useTransition, useRef, useCallback } from 'react'
import {
    useQueryState,
    useQueryStateBatch,
    queryUpdate,
    parseAsInteger,
    parseAsString,
    parseAsBoolean,
    parseAsArrayOf,
    type QueryUpdate,
} from '@/lib/query-state'
import { SearchField } from './SearchField'
import { FilterDialog, type FilterState } from './FilterDialog'
import { FilterChips } from './FilterChips'
import { Pagination } from './Pagination'
import { JobItemRow } from './JobItemRow'
import { useSavedCompanies } from '@/hooks/use-saved-companies'
import type { JobMarker } from '@/types'
import { ExperienceLevel } from '@/types'
import { countActiveFilters, filterJobs, parseSearchText } from '@/utils/job-filters'
import { getJobSalaryValue } from '@/utils/format'
import { EmptyStateNoResults } from './EmptyStateNoResults'
import { useSyncedSearchParam } from '@/hooks/use-synced-search-param'
import { FilterIcon } from './icons'
import { useShowSalary } from '@/hooks/use-show-salary'

type Job = JobMarker

const PAGE_SIZE = 50

const AGE_FILTER_PARSER = parseAsInteger.withDefault(null as unknown as number)
const COMPANIES_PARSER = parseAsArrayOf(parseAsString)
const EXCLUDE_COMPANIES_PARSER = parseAsArrayOf(parseAsString)
const REMOTE_ONLY_PARSER = parseAsBoolean.withDefault(false)
const MIN_SALARY_PARSER = parseAsInteger
const EXPERIENCE_PARSER = parseAsString
const LOCATIONS_PARSER = parseAsArrayOf(parseAsString)
const WATCHLIST_ONLY_PARSER = parseAsBoolean.withDefault(false)
const PAGE_PARSER = parseAsInteger.withDefault(1)

type SortOption = 'location' | 'title' | 'company' | 'recent' | 'experience' | 'salary'

const chipColors: Record<string, { color: string; bg: string; text: string }> = {
    loc: {
        color: 'var(--c-blue)',
        bg: 'bg-[color-mix(in_oklab,var(--c-blue)_15%,transparent)]',
        text: 'text-[var(--c-blue)]',
    },
    inc: {
        color: 'var(--c-emerald)',
        bg: 'bg-[color-mix(in_oklab,var(--c-emerald)_15%,transparent)]',
        text: 'text-[var(--c-emerald)]',
    },
    exc: {
        color: '#ef4444',
        bg: 'bg-[color-mix(in_oklab,#ef4444_15%,transparent)]',
        text: 'text-[#ef4444]',
    },
    remote: {
        color: 'var(--c-violet)',
        bg: 'bg-[color-mix(in_oklab,var(--c-violet)_15%,transparent)]',
        text: 'text-[var(--c-violet)]',
    },
    salary: {
        color: 'var(--c-amber)',
        bg: 'bg-[color-mix(in_oklab,var(--c-amber)_15%,transparent)]',
        text: 'text-[var(--c-amber)]',
    },
    exp: {
        color: 'var(--c-violet)',
        bg: 'bg-[color-mix(in_oklab,var(--c-violet)_15%,transparent)]',
        text: 'text-[var(--c-violet)]',
    },
    watchlist: {
        color: 'var(--c-amber)',
        bg: 'bg-[color-mix(in_oklab,var(--c-amber)_15%,transparent)]',
        text: 'text-[var(--c-amber)]',
    },
    age: {
        color: 'var(--c-blue)',
        bg: 'bg-[color-mix(in_oklab,var(--c-blue)_15%,transparent)]',
        text: 'text-[var(--c-blue)]',
    },
}

interface AllJobsListProps {
    jobs: Job[]
    hideCompanyName?: boolean
    now?: number
}

interface JobWithTimestamp extends Job {
    _dateTimestamp: number | null
}

function normalizeForCompare(str: string): string {
    return str.trim()
}

function compareStrings(a: string, b: string): number {
    return normalizeForCompare(a).localeCompare(normalizeForCompare(b), undefined, {
        sensitivity: 'base',
    })
}

function getExperienceValue(experience: string | null | undefined): number {
    if (!experience) return Infinity // Jobs without experience go to the end
    const numberMatch = experience.match(/\d+/)
    return numberMatch ? parseInt(numberMatch[0], 10) : Infinity
}

export function AllJobsList({ jobs, hideCompanyName = false, now: nowProp }: AllJobsListProps) {
    const [ageFilter, setAgeFilter] = useQueryState('age', AGE_FILTER_PARSER)
    const [localSearchText, setLocalSearchText, debouncedSearchText] = useSyncedSearchParam('search')
    const [sortBy, setSortBy] = useState<SortOption>('recent')
    const [isPending, startTransition] = useTransition()
    const [now] = useState<number>(() => nowProp ?? Date.now())
    const [filterOpen, setFilterOpen] = useState(false)
    const [showSalary, setShowSalary] = useShowSalary()
    const applyQueryUpdates = useQueryStateBatch()
    const [companies, setCompanies] = useQueryState('companies', COMPANIES_PARSER)
    const [excludeCompanies, setExcludeCompanies] = useQueryState('exclude', EXCLUDE_COMPANIES_PARSER)
    const [remoteOnly, setRemoteOnly] = useQueryState('remote', REMOTE_ONLY_PARSER)
    const [minSalary, setMinSalary] = useQueryState('minSalary', MIN_SALARY_PARSER)
    const [experience, setExperience] = useQueryState('exp', EXPERIENCE_PARSER)
    const [locations, setLocations] = useQueryState('locations', LOCATIONS_PARSER)
    const [watchlistOnly, setWatchlistOnly] = useQueryState('watchlist', WATCHLIST_ONLY_PARSER)
    const { savedCompanyNames } = useSavedCompanies()
    const defaultLocationsSet = useRef(false)
    useEffect(() => {
        if (!defaultLocationsSet.current && locations.length === 0) {
            defaultLocationsSet.current = true
            setLocations(['United States'])
        }
    }, [locations, setLocations])

    const extra = useMemo(
        () => ({
            companies,
            excludeCompanies,
            locations,
            remoteOnly,
            minSalary,
            experience: (experience as ExperienceLevel | null) ?? null,
            watchlistOnly,
        }),
        [companies, excludeCompanies, locations, remoteOnly, minSalary, experience, watchlistOnly],
    )

    const handleSearchKeyDown = useCallback(
        (e: React.KeyboardEvent<HTMLInputElement>) => {
            if (e.key !== 'Enter') return
            const text = localSearchText
            const parsed = parseSearchText(text)
            let newSearch = text
            const updates: QueryUpdate[] = []

            if (parsed.company && !companies.includes(parsed.company)) {
                updates.push(queryUpdate('companies', COMPANIES_PARSER, [...companies, parsed.company]))
                newSearch = newSearch.replace(/@company:[^@]+?(?=\s*@|\s*$)/gi, '').trim()
            }

            if (parsed.location && !locations.includes(parsed.location)) {
                updates.push(queryUpdate('locations', LOCATIONS_PARSER, [...locations, parsed.location]))
                newSearch = newSearch.replace(/@location:[^@]+?(?=\s*@|\s*$)/gi, '').trim()
            }

            if (parsed.age !== null) {
                updates.push(queryUpdate('age', AGE_FILTER_PARSER, parsed.age))
                newSearch = newSearch.replace(/@age:\d+/gi, '').trim()
            }

            if (updates.length > 0) applyQueryUpdates(updates)
            if (newSearch !== text) {
                setLocalSearchText(newSearch)
            }
        },
        [localSearchText, companies, locations, applyQueryUpdates, setLocalSearchText],
    )

    const hasJobs = jobs.length > 0

    const jobsWithTimestamps = useMemo(() => {
        return jobs.map((job): JobWithTimestamp => {
            let timestamp: number | null = null
            if (job.posted_at) {
                try {
                    const date = new Date(job.posted_at)
                    const timeValue = date.getTime()
                    timestamp = isNaN(timeValue) ? null : timeValue
                } catch {
                    timestamp = null
                }
            }
            return { ...job, _dateTimestamp: timestamp }
        })
    }, [jobs])

    const parsedSearchAge = useMemo(() => parseSearchText(debouncedSearchText || '').age, [debouncedSearchText])
    useEffect(() => {
        if (parsedSearchAge !== null && parsedSearchAge !== ageFilter) {
            startTransition(() => {
                setAgeFilter(parsedSearchAge)
            })
        }
    }, [parsedSearchAge, ageFilter, setAgeFilter])

    const processedJobs = useMemo(() => {
        const filtered = filterJobs(
            jobsWithTimestamps,
            {
                ...extra,
                searchText: debouncedSearchText,
                postedWithin: ageFilter ?? null,
            },
            { now, savedCompanyNames },
        )
        const sorted = [...filtered]
        switch (sortBy) {
            case 'location':
                sorted.sort((a, b) => compareStrings(a.location, b.location))
                break
            case 'company':
                sorted.sort((a, b) => compareStrings(a.company, b.company))
                break
            case 'recent':
                sorted.sort((a, b) => {
                    const timestampA = a._dateTimestamp
                    const timestampB = b._dateTimestamp
                    if (timestampA === null && timestampB === null) return 0
                    if (timestampA === null) return 1
                    if (timestampB === null) return -1
                    return timestampB - timestampA // Newest first
                })
                break
            case 'experience':
                sorted.sort((a, b) => {
                    const expA = getExperienceValue(a.experience)
                    const expB = getExperienceValue(b.experience)
                    return expA - expB // Lower experience first (entry level first)
                })
                break
            case 'salary':
                sorted.sort((a, b) => {
                    const salaryA = getJobSalaryValue(a)
                    const salaryB = getJobSalaryValue(b)
                    return salaryB - salaryA // Higher salary first
                })
                break
            case 'title':
            default:
                sorted.sort((a, b) => compareStrings(a.title, b.title))
                break
        }

        return sorted
    }, [jobsWithTimestamps, debouncedSearchText, sortBy, ageFilter, extra, savedCompanyNames, now])

    // Pagination — slice the filtered/sorted set (no nested scroll container).
    const [page, setPage] = useQueryState('page', PAGE_PARSER)
    const totalPages = Math.max(1, Math.ceil(processedJobs.length / PAGE_SIZE))
    const currentPage = Math.min(Math.max(1, page ?? 1), totalPages)
    const pageJobs = processedJobs.slice((currentPage - 1) * PAGE_SIZE, currentPage * PAGE_SIZE)
    const topRef = useRef<HTMLDivElement>(null)

    // Reset to page 1 when the result set changes (search / sort / filters).
    const filterSignature = JSON.stringify([
        debouncedSearchText,
        sortBy,
        ageFilter,
        companies,
        excludeCompanies,
        locations,
        remoteOnly,
        minSalary,
        experience,
        watchlistOnly,
    ])
    const lastFilterSignatureRef = useRef(filterSignature)
    useEffect(() => {
        if (lastFilterSignatureRef.current === filterSignature) return
        lastFilterSignatureRef.current = filterSignature
        if (page !== 1) {
            startTransition(() => {
                setPage(1)
            })
        }
    }, [filterSignature, page, setPage])

    const goToPage = (p: number) => {
        const next = Math.min(Math.max(1, p), totalPages)
        startTransition(() => {
            setPage(next)
        })
        topRef.current?.scrollIntoView({ block: 'start' })
    }

    const handleSortChange = (value: SortOption) => {
        startTransition(() => {
            setSortBy(value)
        })
    }

    const currentFilters: FilterState = {
        companies: extra.companies,
        excludeCompanies: extra.excludeCompanies,
        locations: extra.locations,
        searchText: localSearchText,
        postedWithin: ageFilter ?? null,
        remoteOnly: extra.remoteOnly,
        minSalary: extra.minSalary,
        experience: extra.experience,
        watchlistOnly: extra.watchlistOnly,
    }

    const activeFilterChips = useMemo(() => {
        const chips: {
            key: string
            label: string
            color: string
            bg: string
            text: string
            onRemove: () => void
        }[] = []

        for (const loc of extra.locations) {
            chips.push({
                key: `loc-${loc}`,
                label: `📍 ${loc}`,
                ...chipColors.loc,
                onRemove: () => setLocations((prev: string[]) => prev.filter((l) => l !== loc)),
            })
        }

        for (const company of extra.companies) {
            chips.push({
                key: `inc-${company}`,
                label: company,
                ...chipColors.inc,
                onRemove: () => setCompanies((prev: string[]) => prev.filter((c) => c !== company)),
            })
        }

        for (const company of extra.excludeCompanies) {
            chips.push({
                key: `exc-${company}`,
                label: `-${company}`,
                ...chipColors.exc,
                onRemove: () => setExcludeCompanies((prev: string[]) => prev.filter((c) => c !== company)),
            })
        }

        if (extra.remoteOnly) {
            chips.push({
                key: 'remote',
                label: 'Remote only',
                ...chipColors.remote,
                onRemove: () => setRemoteOnly(false),
            })
        }

        if (ageFilter != null) {
            chips.push({
                key: 'age',
                label: `Posted ${ageFilter === 1 ? '24h' : `${ageFilter} days`}`,
                ...chipColors.age,
                onRemove: () => setAgeFilter(null),
            })
        }

        if (extra.minSalary != null) {
            const label = extra.minSalary === 1 ? 'Has salary' : `$${Math.round(extra.minSalary / 1000)}k+`
            chips.push({
                key: 'salary',
                label,
                ...chipColors.salary,
                onRemove: () => setMinSalary(null),
            })
        }

        if (extra.experience) {
            chips.push({
                key: 'exp',
                label: extra.experience.charAt(0).toUpperCase() + extra.experience.slice(1),
                ...chipColors.exp,
                onRemove: () => setExperience(null),
            })
        }

        if (extra.watchlistOnly) {
            chips.push({
                key: 'watchlist',
                label: '☆ Watchlist',
                ...chipColors.watchlist,
                onRemove: () => setWatchlistOnly(false),
            })
        }

        return chips
    }, [
        extra,
        ageFilter,
        setAgeFilter,
        setCompanies,
        setExcludeCompanies,
        setLocations,
        setRemoteOnly,
        setMinSalary,
        setExperience,
        setWatchlistOnly,
    ])

    const appliedActiveCount = countActiveFilters(currentFilters)

    const handleApplyFilters = (f: FilterState) => {
        applyQueryUpdates([
            queryUpdate('companies', COMPANIES_PARSER, f.companies),
            queryUpdate('exclude', EXCLUDE_COMPANIES_PARSER, f.excludeCompanies),
            queryUpdate('locations', LOCATIONS_PARSER, f.locations),
            queryUpdate('remote', REMOTE_ONLY_PARSER, f.remoteOnly),
            queryUpdate('minSalary', MIN_SALARY_PARSER, f.minSalary),
            queryUpdate('exp', EXPERIENCE_PARSER, f.experience ?? null),
            queryUpdate('watchlist', WATCHLIST_ONLY_PARSER, f.watchlistOnly),
            queryUpdate('age', AGE_FILTER_PARSER, f.postedWithin),
        ])
        if (f.searchText !== localSearchText) setLocalSearchText(f.searchText)
    }

    return (
        <div className='space-y-4'>
            {/* Search + controls */}
            <div className='space-y-3'>
                <div className='flex items-stretch gap-2'>
                    <SearchField
                        value={localSearchText}
                        onChange={setLocalSearchText}
                        onKeyDown={handleSearchKeyDown}
                        placeholder={hasJobs ? 'Search jobs (@company:Deepmind @location:SF engineer)' : 'No roles yet'}
                        disabled={!hasJobs}
                        className='flex-1'
                        ariaLabel='Search jobs'
                    />
                    <button
                        type='button'
                        onClick={() => setFilterOpen(true)}
                        disabled={!hasJobs}
                        aria-label='Filter jobs'
                        className='inline-flex shrink-0 cursor-pointer items-center gap-2 rounded-md border-2 border-dotted border-[var(--line-strong)] bg-[var(--paper-3)] px-4 text-sm font-medium text-[var(--ink-soft)] transition-colors hover:text-[var(--ink)] disabled:cursor-not-allowed disabled:opacity-50'
                    >
                        <FilterIcon className='size-4' aria-hidden />
                        {appliedActiveCount > 0 && (
                            <span className='rounded-md bg-[var(--violet-tint)] px-1.5 py-0.5 text-[11px] font-medium text-[var(--violet-deep)]'>
                                {appliedActiveCount}
                            </span>
                        )}
                    </button>
                </div>

                <FilterChips chips={activeFilterChips} />
            </div>

            {/* Results info */}
            {processedJobs.length > 0 && (
                <div className='text-[13px] text-[var(--ink-mute)]'>
                    <span>
                        Showing {pageJobs.length.toLocaleString()} of {processedJobs.length.toLocaleString()} job
                        {processedJobs.length === 1 ? '' : 's'}
                    </span>
                </div>
            )}

            {/* Job list — single column, paginated (no nested scroll) */}
            <div ref={topRef} className='scroll-mt-4 overflow-hidden rounded-xl'>
                {isPending ? (
                    <div className='flex flex-col items-center justify-center px-6 py-16 text-center'>
                        <div className='mb-4 size-7 animate-spin rounded-full border-2 border-[var(--line-strong)] border-t-[var(--violet)]' />
                        <p className='m-0 text-[14px] font-medium text-[var(--ink-soft)]'>Loading jobs…</p>
                    </div>
                ) : processedJobs.length === 0 ? (
                    <EmptyStateNoResults title='No jobs found' subtitle='Try adjusting your search or filters' />
                ) : (
                    pageJobs.map((job, i) => (
                        <JobItemRow
                            key={`${job.ats_id || job.id || 'unknown'}-${(currentPage - 1) * PAGE_SIZE + i}`}
                            job={job}
                            index={i}
                            currentPage={currentPage}
                            pageSize={PAGE_SIZE}
                            hideCompanyName={hideCompanyName}
                            now={now}
                            showSalary={showSalary}
                        />
                    ))
                )}
            </div>

            {!isPending && <Pagination currentPage={currentPage} totalPages={totalPages} onPageChange={goToPage} />}

            <FilterDialog
                isOpen={filterOpen}
                onClose={() => setFilterOpen(false)}
                jobs={jobs}
                current={currentFilters}
                onApplyFilters={handleApplyFilters}
                sortBy={sortBy}
                onSortChange={handleSortChange}
                showSalary={showSalary}
                onShowSalaryChange={setShowSalary}
                now={now}
                savedCompanyNames={savedCompanyNames}
            />
        </div>
    )
}
