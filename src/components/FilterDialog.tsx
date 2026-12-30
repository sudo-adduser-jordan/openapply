'use client'

import { useState, useMemo, useEffect, useId, useRef } from 'react'
import clsx from 'clsx'
import type { JobMarker } from '@/types'
import { SelectList } from './SelectList'
import { SearchField } from './SearchField'
import { ExperienceLevel } from '@/types'
import { XIcon } from './icons'
import { countActiveFilters, filterJobs, HAS_SALARY_FILTER_VALUE } from '@/utils/job-filters'
import { useModalDialog } from '@/hooks/use-modal-dialog'

export { countActiveFilters }

export interface FilterState {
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

export const EMPTY_FILTERS: FilterState = {
    companies: [],
    excludeCompanies: [],
    locations: [],
    searchText: '',
    postedWithin: null,
    remoteOnly: false,
    minSalary: null,
    experience: null,
    watchlistOnly: false,
}

type SortOption = 'location' | 'title' | 'company' | 'recent' | 'experience' | 'salary'

interface FilterDialogProps {
    isOpen: boolean
    onClose: () => void
    jobs: JobMarker[]
    onApplyFilters: (filters: FilterState) => void
    current: FilterState
    sortBy: SortOption
    onSortChange: (value: SortOption) => void
    showSalary: boolean
    onShowSalaryChange: (value: boolean) => void
    now?: number
    savedCompanyNames?: string[]
}

const pill = (active: boolean) =>
    clsx(
        'inline-flex min-h-6 cursor-pointer items-center gap-1.5 rounded-md px-3 py-1 text-[12px] font-medium transition-colors',
        active ? 'bg-[var(--violet-tint)] text-[var(--violet-deep)]' : 'bg-[var(--paper-3)] text-[var(--ink-soft)] hover:text-[var(--ink)]',
    )

const labelCls = 'block text-[11px] font-medium uppercase tracking-wide text-[var(--ink-mute)] mb-2'

const SALARY_TIERS: { label: string; value: number | null }[] = [
    { label: 'Any', value: null },
    { label: 'Has salary', value: HAS_SALARY_FILTER_VALUE },
    { label: '$100k+', value: 100000 },
    { label: '$150k+', value: 150000 },
    { label: '$200k+', value: 200000 },
    { label: '$300k+', value: 300000 },
]

const EXPERIENCE_LEVELS: { label: string; value: ExperienceLevel | null }[] = [
    { label: 'Any', value: null },
    { label: 'Entry', value: 'entry' },
    { label: 'Mid', value: 'mid' },
    { label: 'Senior', value: 'senior' },
]

const POSTED_OPTIONS: { label: string; value: number | null }[] = [
    { label: 'Any time', value: null },
    { label: '24h', value: 1 },
    { label: '7 days', value: 7 },
    { label: '30 days', value: 30 },
]

const SORT_OPTIONS: { value: SortOption; label: string }[] = [
    { value: 'recent', label: 'Recent' },
    { value: 'salary', label: 'Salary' },
    { value: 'experience', label: 'Experience' },
    { value: 'company', label: 'Company' },
    { value: 'title', label: 'Title' },
    { value: 'location', label: 'Location' },
]

const NO_SAVED_COMPANIES: string[] = []

export function FilterDialog({
    isOpen,
    onClose,
    jobs,
    onApplyFilters,
    current,
    sortBy,
    onSortChange,
    showSalary,
    onShowSalaryChange,
    now,
    savedCompanyNames = NO_SAVED_COMPANIES,
}: FilterDialogProps) {
    const [filters, setFilters] = useState<FilterState>(() => current)
    const [draftSortBy, setDraftSortBy] = useState<SortOption>(sortBy)
    const [draftShowSalary, setDraftShowSalary] = useState(showSalary)
    const [companySearchText, setCompanySearchText] = useState('')
    const [locationSearchText, setLocationSearchText] = useState('')
    const dialogRef = useModalDialog(isOpen)
    const titleId = useId()
    const appliedRef = useRef({ current, sortBy, showSalary })

    useEffect(() => {
        appliedRef.current = { current, sortBy, showSalary }
    }, [current, sortBy, showSalary])

    useEffect(() => {
        if (!isOpen) return
        const applied = appliedRef.current
        setFilters(applied.current)
        setDraftSortBy(applied.sortBy)
        setDraftShowSalary(applied.showSalary)
        setCompanySearchText('')
        setLocationSearchText('')
    }, [isOpen])

    const companies = useMemo(() => {
        const c = new Set<string>()
        jobs.forEach((job) => {
            const company = job.company?.trim()
            if (company) c.add(company)
        })
        return Array.from(c).sort()
    }, [jobs])

    const filteredCompanies = useMemo(() => {
        if (!companySearchText) return companies
        const q = companySearchText.toLowerCase()
        return companies.filter((c) => c.toLowerCase().includes(q))
    }, [companies, companySearchText])

    const locations = useMemo(() => {
        const l = new Set<string>()
        jobs.forEach((job) => {
            const loc = job.location?.trim()
            if (loc) l.add(loc)
        })
        return Array.from(l).sort()
    }, [jobs])

    const filteredLocations = useMemo(() => {
        if (!locationSearchText) return locations
        const q = locationSearchText.toLowerCase()
        return locations.filter((l) => l.toLowerCase().includes(q))
    }, [locations, locationSearchText])

    const matchCount = useMemo(() => filterJobs(jobs, filters, { now, savedCompanyNames }).length, [jobs, filters, now, savedCompanyNames])
    const activeCount = countActiveFilters(filters)
    const canReset = activeCount > 0 || draftSortBy !== 'recent' || draftShowSalary

    // Companies cycle through three states: off → include → exclude → off.
    const cycleCompany = (value: string) => {
        setFilters((f) => {
            const inc = new Set(f.companies)
            const exc = new Set(f.excludeCompanies)
            if (inc.has(value)) {
                inc.delete(value)
                exc.add(value)
            } else if (exc.has(value)) {
                exc.delete(value)
            } else {
                inc.add(value)
            }
            return {
                ...f,
                companies: Array.from(inc),
                excludeCompanies: Array.from(exc),
            }
        })
    }

    const cycleLocation = (value: string) => {
        setFilters((f) => {
            const locs = new Set(f.locations)
            if (locs.has(value)) locs.delete(value)
            else locs.add(value)
            return { ...f, locations: Array.from(locs) }
        })
    }

    const handleApply = () => {
        onSortChange(draftSortBy)
        onShowSalaryChange(draftShowSalary)
        onApplyFilters(filters)
        onClose()
    }

    const handleReset = () => {
        setFilters(EMPTY_FILTERS)
        setDraftSortBy('recent')
        setDraftShowSalary(false)
        setCompanySearchText('')
        setLocationSearchText('')
    }

    return (
        <dialog
            ref={dialogRef}
            closedby='any'
            aria-labelledby={titleId}
            onClose={() => {
                if (isOpen) onClose()
            }}
            className='app-dialog max-h-[86vh] w-[calc(100%-2.5rem)] max-w-[860px] border-0 bg-[var(--paper-2)] p-0 text-[var(--ink)] shadow-[0_24px_64px_rgba(0,0,0,0.6)]'
        >
            {/* Header */}
            <div className='flex items-center justify-between px-5 py-4'>
                <div className='flex items-center gap-2'>
                    <h2 id={titleId} className='lab-header m-0 text-[16px] font-normal tracking-tight'>
                        Filter jobs
                    </h2>
                    {activeCount > 0 && (
                        <span className='rounded-md bg-[var(--violet-tint)] px-2 py-0.5 text-[11px] font-medium text-[var(--violet-deep)]'>
                            {activeCount} active
                        </span>
                    )}
                </div>
                <button
                    type='button'
                    onClick={onClose}
                    className='grid size-7 place-items-center rounded-md text-[var(--ink-mute)] transition-colors hover:bg-[var(--paper-3)] hover:text-[var(--ink)]'
                    aria-label='Close'
                >
                    <XIcon className='size-4' />
                </button>
            </div>

            {/* Content */}
            <div className='min-h-0 flex-1 space-y-5 overflow-y-auto p-5'>
                {/* Keyword search */}
                <div>
                    <label htmlFor='filter-keyword-search' className={labelCls}>
                        Search by keyword
                    </label>
                    <SearchField
                        id='filter-keyword-search'
                        value={filters.searchText}
                        onChange={(v) => setFilters((f) => ({ ...f, searchText: v }))}
                        onKeyDown={(e) => {
                            if (e.key === 'Enter') {
                                e.preventDefault()
                                if (e.nativeEvent.isComposing || e.keyCode === 229) return
                                handleApply()
                            }
                        }}
                        placeholder='Title, company, location…'
                    />
                </div>

                {/* Quick filters */}
                <div role='group' aria-labelledby='filter-quick-label'>
                    <span id='filter-quick-label' className={labelCls}>
                        Quick filters
                    </span>
                    <div className='flex flex-wrap gap-2'>
                        <button
                            type='button'
                            onClick={() => setFilters((f) => ({ ...f, remoteOnly: !f.remoteOnly }))}
                            className={pill(filters.remoteOnly)}
                            aria-pressed={filters.remoteOnly}
                        >
                            Remote
                        </button>
                        <button
                            type='button'
                            onClick={() => setFilters((f) => ({ ...f, watchlistOnly: !f.watchlistOnly }))}
                            className={pill(filters.watchlistOnly)}
                            aria-pressed={filters.watchlistOnly}
                        >
                            ☆ Watchlist
                        </button>
                    </div>
                </div>

                {/* Sort */}
                <div role='group' aria-labelledby='filter-sort-label'>
                    <span id='filter-sort-label' className={labelCls}>
                        Sort by
                    </span>
                    <div className='flex flex-wrap gap-2'>
                        {SORT_OPTIONS.map((option) => (
                            <button
                                key={option.value}
                                type='button'
                                onClick={() => setDraftSortBy(option.value)}
                                className={pill(draftSortBy === option.value)}
                                aria-pressed={draftSortBy === option.value}
                            >
                                {option.label}
                            </button>
                        ))}
                    </div>
                </div>

                {/* Segmented controls */}
                <div className='grid grid-cols-1 gap-5 sm:grid-cols-2'>
                    <div role='group' aria-labelledby='filter-posted-label'>
                        <span id='filter-posted-label' className={labelCls}>
                            Posted within
                        </span>
                        <div className='flex flex-wrap gap-2'>
                            {POSTED_OPTIONS.map((o) => (
                                <button
                                    key={o.label}
                                    type='button'
                                    onClick={() => setFilters((f) => ({ ...f, postedWithin: o.value }))}
                                    className={pill(filters.postedWithin === o.value)}
                                    aria-pressed={filters.postedWithin === o.value}
                                >
                                    {o.label}
                                </button>
                            ))}
                        </div>
                    </div>
                    <div role='group' aria-labelledby='filter-experience-label'>
                        <span id='filter-experience-label' className={labelCls}>
                            Experience
                        </span>
                        <div className='flex flex-wrap gap-2'>
                            {EXPERIENCE_LEVELS.map((o) => (
                                <button
                                    key={o.label}
                                    type='button'
                                    onClick={() => setFilters((f) => ({ ...f, experience: o.value }))}
                                    className={pill(filters.experience === o.value)}
                                    aria-pressed={filters.experience === o.value}
                                >
                                    {o.label}
                                </button>
                            ))}
                        </div>
                    </div>
                    <div className='sm:col-span-2' role='group' aria-labelledby='filter-salary-label'>
                        <span id='filter-salary-label' className={labelCls}>
                            Salary
                        </span>
                        <div className='flex flex-wrap items-center gap-2'>
                            {SALARY_TIERS.map((o) => (
                                <button
                                    key={o.label}
                                    type='button'
                                    onClick={() => setFilters((f) => ({ ...f, minSalary: o.value }))}
                                    className={pill(filters.minSalary === o.value)}
                                    aria-pressed={filters.minSalary === o.value}
                                >
                                    {o.label}
                                </button>
                            ))}
                            <span aria-hidden='true' className='mx-1 h-5 w-px bg-[var(--line)]' />
                            <button
                                type='button'
                                onClick={() => setDraftShowSalary((value) => !value)}
                                className={pill(!draftShowSalary)}
                                aria-pressed={!draftShowSalary}
                                title='Hide the salary column in the job table'
                            >
                                Hide salary
                            </button>
                        </div>
                    </div>
                </div>

                {/* Companies — click once to include, again to exclude, again to clear */}
                <SelectList
                    title='Companies'
                    placeholder='Search companies…'
                    items={filteredCompanies}
                    included={filters.companies}
                    excluded={filters.excludeCompanies}
                    searchText={companySearchText}
                    onSearchChange={setCompanySearchText}
                    onCycle={cycleCompany}
                    onClear={() => setFilters((f) => ({ ...f, companies: [], excludeCompanies: [] }))}
                    uppercase
                />

                {/* Locations — click to toggle include/clear */}
                <SelectList
                    title='Locations'
                    placeholder='Search locations…'
                    items={filteredLocations}
                    included={filters.locations}
                    excluded={[]}
                    searchText={locationSearchText}
                    onSearchChange={setLocationSearchText}
                    onCycle={cycleLocation}
                    onClear={() => setFilters((f) => ({ ...f, locations: [] }))}
                />
            </div>

            {/* Footer */}
            <div className='flex items-center justify-between gap-4 px-5 py-4'>
                <button
                    type='button'
                    onClick={handleReset}
                    disabled={!canReset}
                    className='text-[13px] text-[var(--ink-mute)] transition-colors hover:text-[var(--ink)] disabled:cursor-not-allowed disabled:opacity-40'
                >
                    Reset all
                </button>
                <div className='flex items-center gap-2'>
                    <button
                        type='button'
                        onClick={onClose}
                        className='min-h-6 rounded-md bg-[var(--paper-3)] px-4 py-1.5 text-[13px] font-medium text-[var(--ink-soft)] transition-colors hover:text-[var(--ink)]'
                    >
                        Cancel
                    </button>
                    <button
                        type='button'
                        onClick={handleApply}
                        className='min-h-6 rounded-md bg-[var(--violet-solid)] px-4 py-1.5 text-[13px] font-medium text-white transition-colors hover:bg-[var(--violet-solid-hover)]'
                    >
                        Show {matchCount.toLocaleString()} {matchCount === 1 ? 'job' : 'jobs'}
                    </button>
                </div>
            </div>
        </dialog>
    )
}
