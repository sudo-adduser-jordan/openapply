'use client'

import { useState, useMemo, useEffect, useId, useRef } from 'react'
import { useQueryState, useQueryStateBatch, queryUpdate, parseAsString } from '@/lib/query-state'
import clsx from 'clsx'
import { fuzzyMatch } from '@/utils/fuzzy-match'
import type { CompanyWithMetadata } from '@/types'
import { CompanyCard } from './CompanyCard'
import { SearchField } from './SearchField'
import { FilterChips } from './FilterChips'
import { EmptyStateNoResults } from './EmptyStateNoResults'
import { useSyncedSearchParam } from '@/hooks/use-synced-search-param'
import { useModalDialog } from '@/hooks/use-modal-dialog'
import { XIcon, FilterIcon } from './icons'

const INITIAL_LIMIT = 100
const DAY_MS = 24 * 60 * 60 * 1000

const chipColors: Record<string, { color: string; bg: string; text: string }> = {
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
    fresh: {
        color: 'var(--c-blue)',
        bg: 'bg-[color-mix(in_oklab,var(--c-blue)_15%,transparent)]',
        text: 'text-[var(--c-blue)]',
    },
    loc: {
        color: 'var(--c-emerald)',
        bg: 'bg-[color-mix(in_oklab,var(--c-emerald)_15%,transparent)]',
        text: 'text-[var(--c-emerald)]',
    },
    dept: {
        color: 'var(--c-violet)',
        bg: 'bg-[color-mix(in_oklab,var(--c-violet)_15%,transparent)]',
        text: 'text-[var(--c-violet)]',
    },
    team: {
        color: 'var(--c-amber)',
        bg: 'bg-[color-mix(in_oklab,var(--c-amber)_15%,transparent)]',
        text: 'text-[var(--c-amber)]',
    },
}

interface CompanyFilterCriteria {
    search: string
    loc: string
    dept: string
    team: string
    remote: boolean
    salary: boolean
    fresh: string
}

const EMPTY_COMPANY_FILTERS: CompanyFilterCriteria = {
    search: '',
    loc: '',
    dept: '',
    team: '',
    remote: false,
    salary: false,
    fresh: '',
}

const POSTED_OPTIONS: { label: string; value: string }[] = [
    { label: 'Any time', value: '' },
    { label: '24h', value: '1' },
    { label: '7 days', value: '7' },
    { label: '30 days', value: '30' },
]

function filterCompanies(companies: CompanyWithMetadata[], filters: CompanyFilterCriteria, now: number): CompanyWithMetadata[] {
    const predicates: ((company: CompanyWithMetadata) => boolean)[] = []
    const search = filters.search.trim().toLowerCase()

    if (search) predicates.push((company) => fuzzyMatch(company.name, search, 0.75))
    if (filters.remote) predicates.push((company) => company.hasRemoteJobs)
    if (filters.salary) predicates.push((company) => company.hasSalary)
    const freshDays = Number(filters.fresh)
    if (filters.fresh && Number.isFinite(freshDays) && freshDays > 0) {
        const cutoff = now - freshDays * DAY_MS
        predicates.push((company) => {
            if (!company.latestPostedAt) return false
            const postedAt = new Date(company.latestPostedAt).getTime()
            return Number.isFinite(postedAt) && postedAt >= cutoff
        })
    }
    if (filters.loc.trim()) {
        const loc = filters.loc.trim().toLowerCase()
        predicates.push((company) => company.locations.some((location) => location.toLowerCase().includes(loc)))
    }
    if (filters.dept.trim()) {
        const dept = filters.dept.trim().toLowerCase()
        predicates.push((company) => company.departments.some((department) => department.toLowerCase().includes(dept)))
    }
    if (filters.team.trim()) {
        const team = filters.team.trim().toLowerCase()
        predicates.push((company) => company.teams.some((entry) => entry.toLowerCase().includes(team)))
    }

    return predicates.length > 0 ? companies.filter((company) => predicates.every((predicate) => predicate(company))) : companies
}

function countCompanyFilters(filters: CompanyFilterCriteria): number {
    return (
        (filters.search.trim() ? 1 : 0) +
        (filters.remote ? 1 : 0) +
        (filters.salary ? 1 : 0) +
        (filters.fresh ? 1 : 0) +
        (filters.loc.trim() ? 1 : 0) +
        (filters.dept.trim() ? 1 : 0) +
        (filters.team.trim() ? 1 : 0)
    )
}

interface CompaniesListProps {
    companies: CompanyWithMetadata[]
}

function PillInput({
    id,
    value,
    onChange,
    placeholder,
    ariaLabel,
}: {
    id: string
    value: string
    onChange: (v: string) => void
    placeholder: string
    ariaLabel: string
}) {
    return (
        <div className='relative'>
            <input
                id={id}
                aria-label={ariaLabel}
                type='text'
                value={value}
                onChange={(e) => onChange(e.target.value)}
                placeholder={placeholder}
                className='h-7 w-full rounded-md border border-dotted border-[var(--line-strong)] bg-[var(--paper-3)] px-2.5 pr-7 text-[12px] text-[var(--ink)] placeholder:text-[var(--ink-mute)] transition-colors focus:border-[var(--brand)] focus:outline-none'
            />
            {value && (
                <button
                    type='button'
                    onClick={() => onChange('')}
                    aria-label={`Clear ${ariaLabel}`}
                    className='absolute right-1.5 top-1/2 grid size-6 -translate-y-1/2 place-items-center text-[11px] text-[var(--ink-mute)] hover:text-[var(--ink)]'
                >
                    ×
                </button>
            )}
        </div>
    )
}

const pill = (active: boolean) =>
    clsx(
        'inline-flex min-h-6 cursor-pointer items-center gap-1.5 rounded-md px-3 py-1 text-[12px] font-medium transition-colors',
        active ? 'bg-[var(--violet-tint)] text-[var(--violet-deep)]' : 'bg-[var(--paper-3)] text-[var(--ink-soft)] hover:text-[var(--ink)]',
    )

const labelCls = 'block text-[11px] font-medium uppercase tracking-wide text-[var(--ink-mute)] mb-2'

function FilterModal({
    open,
    onClose,
    activeCount,
    footer,
    children,
}: {
    open: boolean
    onClose: () => void
    activeCount: number
    footer: React.ReactNode
    children: React.ReactNode
}) {
    const dialogRef = useModalDialog(open)
    const titleId = useId()

    return (
        <dialog
            ref={dialogRef}
            closedby='any'
            aria-labelledby={titleId}
            onClose={() => {
                if (open) onClose()
            }}
            className='app-dialog max-h-[86vh] w-[calc(100%-2.5rem)] max-w-[460px] border-0 bg-[var(--paper-2)] p-0 text-[var(--ink)] shadow-[0_24px_64px_rgba(0,0,0,0.6)]'
        >
            <div className='flex items-center justify-between px-5 py-4'>
                <div className='flex items-center gap-2'>
                    <h2 id={titleId} className='lab-header m-0 text-[16px] font-normal tracking-tight'>
                        Filters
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
                    aria-label='Close'
                    className='grid size-7 place-items-center rounded-md text-[var(--ink-mute)] transition-colors hover:bg-[var(--paper-3)] hover:text-[var(--ink)]'
                >
                    <XIcon className='size-4' />
                </button>
            </div>
            <div className='min-h-0 flex-1 space-y-5 overflow-y-auto p-5'>{children}</div>
            <div className='flex items-center justify-between gap-4 px-5 py-4'>{footer}</div>
        </dialog>
    )
}

export function CompaniesList({ companies }: CompaniesListProps) {
    const [localSearchText, setLocalSearchText, debouncedSearchText] = useSyncedSearchParam('search')
    const [loc, setLoc] = useQueryState('loc')
    const [dept, setDept] = useQueryState('dept')
    const [team, setTeam] = useQueryState('team')

    // Pill filters
    const [remote, setRemote] = useQueryState('remote', {
        defaultValue: '',
        clearOnDefault: true,
    })
    const [salary, setSalary] = useQueryState('salary', {
        defaultValue: '',
        clearOnDefault: true,
    })
    const [fresh, setFresh] = useQueryState('fresh', {
        defaultValue: '',
        clearOnDefault: true,
    })

    const applyQueryUpdates = useQueryStateBatch()
    const [showFilterModal, setShowFilterModal] = useState(false)
    const [visibleCount, setVisibleCount] = useState(INITIAL_LIMIT)
    const [now] = useState(() => Date.now())
    const [draftFilters, setDraftFilters] = useState<CompanyFilterCriteria>(EMPTY_COMPANY_FILTERS)

    const defaultLocSet = useRef(false)
    useEffect(() => {
        if (!defaultLocSet.current && !loc) {
            defaultLocSet.current = true
            setLoc('United States')
        }
    }, [loc, setLoc])

    const appliedFilters = useMemo<CompanyFilterCriteria>(
        () => ({
            search: debouncedSearchText,
            loc,
            dept,
            team,
            remote: !!remote,
            salary: !!salary,
            fresh,
        }),
        [debouncedSearchText, loc, dept, team, remote, salary, fresh],
    )
    const appliedActiveCount = countCompanyFilters({
        ...appliedFilters,
        search: localSearchText,
    })
    const draftActiveCount = countCompanyFilters(draftFilters)

    const filteredCompanies = useMemo(() => filterCompanies(companies, appliedFilters, now), [companies, appliedFilters, now])

    const displayCompanies = filteredCompanies.slice(0, visibleCount)
    const hasMore = visibleCount < filteredCompanies.length
    const someFilterActive = appliedActiveCount > 0

    const activeFilterChips = useMemo(() => {
        const chips: {
            key: string
            label: string
            color: string
            bg: string
            text: string
            onRemove: () => void
        }[] = []
        if (remote)
            chips.push({
                key: 'remote',
                label: 'Remote',
                ...chipColors.remote,
                onRemove: () => setRemote(''),
            })
        if (salary)
            chips.push({
                key: 'salary',
                label: 'Has salary',
                ...chipColors.salary,
                onRemove: () => setSalary(''),
            })
        if (fresh) {
            const label =
                fresh === '1' ? 'Posted 24h' : fresh === '7' ? 'Posted 7 days' : fresh === '30' ? 'Posted 30 days' : `Posted ${fresh}d`
            chips.push({
                key: 'fresh',
                label,
                ...chipColors.fresh,
                onRemove: () => setFresh(''),
            })
        }
        if (loc)
            chips.push({
                key: 'loc',
                label: loc,
                ...chipColors.loc,
                onRemove: () => setLoc(null),
            })
        if (dept)
            chips.push({
                key: 'dept',
                label: dept,
                ...chipColors.dept,
                onRemove: () => setDept(null),
            })
        if (team)
            chips.push({
                key: 'team',
                label: team,
                ...chipColors.team,
                onRemove: () => setTeam(null),
            })
        return chips
    }, [remote, salary, fresh, loc, dept, team, setRemote, setSalary, setFresh, setLoc, setDept, setTeam])

    const openFilters = () => {
        setDraftFilters({
            search: localSearchText,
            loc,
            dept,
            team,
            remote: !!remote,
            salary: !!salary,
            fresh,
        })
        setShowFilterModal(true)
    }

    const applyDraftFilters = () => {
        applyQueryUpdates([
            queryUpdate('loc', parseAsString, draftFilters.loc.trim() || null),
            queryUpdate('dept', parseAsString, draftFilters.dept.trim() || null),
            queryUpdate('team', parseAsString, draftFilters.team.trim() || null),
            queryUpdate('remote', parseAsString, draftFilters.remote ? '1' : null),
            queryUpdate('salary', parseAsString, draftFilters.salary ? '1' : null),
            queryUpdate('fresh', parseAsString, draftFilters.fresh || null),
        ])
        setLocalSearchText(draftFilters.search)
        setShowFilterModal(false)
    }

    const draftMatchCount = useMemo(() => filterCompanies(companies, draftFilters, now).length, [companies, draftFilters, now])

    return (
        <div className='space-y-4'>
            <div className='flex items-stretch gap-2'>
                <SearchField
                    value={localSearchText}
                    onChange={setLocalSearchText}
                    placeholder='Search companies…'
                    className='flex-1'
                    ariaLabel='Search companies'
                />
                <button
                    type='button'
                    aria-label='Filter companies'
                    onClick={openFilters}
                    className='inline-flex shrink-0 cursor-pointer items-center gap-2 rounded-md border-2 border-dotted border-[var(--line-strong)] bg-[var(--paper-3)] px-4 text-sm font-medium text-[var(--ink-soft)] transition-colors hover:text-[var(--ink)]'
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

            {/* Results info */}
            {(hasMore || someFilterActive) && filteredCompanies.length > 0 && (
                <div className='text-[13px] text-[var(--ink-mute)]'>
                    {hasMore ? (
                        <span>
                            Showing {displayCompanies.length.toLocaleString()} of {filteredCompanies.length.toLocaleString()} companies
                        </span>
                    ) : (
                        <span>
                            {filteredCompanies.length.toLocaleString()} compan
                            {filteredCompanies.length === 1 ? 'y' : 'ies'}
                        </span>
                    )}
                </div>
            )}

            {/* Companies grid */}
            {displayCompanies.length === 0 ? (
                <EmptyStateNoResults title='No companies found' subtitle='Try adjusting your search or filters' />
            ) : (
                <div className='overflow-hidden'>
                    <div className='-mb-px -mr-px grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3'>
                        {displayCompanies.map(({ name, jobCount, hasNewJobs }) => (
                            <CompanyCard key={name} name={name} jobCount={jobCount} hasNewJobs={hasNewJobs} />
                        ))}
                    </div>

                    {hasMore && (
                        <div className='flex justify-center py-6'>
                            <button
                                type='button'
                                onClick={() => setVisibleCount(filteredCompanies.length)}
                                className='cursor-pointer rounded-md border border-dotted border-[var(--line-strong)] px-5 py-2 text-[13px] font-medium text-[var(--ink-soft)] transition-colors hover:border-[var(--ink-soft)] hover:text-[var(--ink)]'
                            >
                                Show more
                            </button>
                        </div>
                    )}
                </div>
            )}

            {/* Filter modal */}
            <FilterModal
                open={showFilterModal}
                onClose={() => setShowFilterModal(false)}
                activeCount={draftActiveCount}
                footer={
                    <>
                        <button
                            type='button'
                            onClick={() => setDraftFilters(EMPTY_COMPANY_FILTERS)}
                            disabled={draftActiveCount === 0}
                            className='text-[13px] text-[var(--ink-mute)] transition-colors hover:text-[var(--ink)] disabled:cursor-not-allowed disabled:opacity-40'
                        >
                            Reset all
                        </button>
                        <div className='flex items-center gap-2'>
                            <button
                                type='button'
                                onClick={() => setShowFilterModal(false)}
                                className='min-h-6 rounded-md bg-[var(--paper-3)] px-4 py-1.5 text-[13px] font-medium text-[var(--ink-soft)] transition-colors hover:text-[var(--ink)]'
                            >
                                Cancel
                            </button>
                            <button
                                type='button'
                                onClick={applyDraftFilters}
                                className='min-h-6 rounded-md bg-[var(--violet-solid)] px-4 py-1.5 text-[13px] font-medium text-white transition-colors hover:bg-[var(--violet-solid-hover)]'
                            >
                                Show {draftMatchCount.toLocaleString()} {draftMatchCount === 1 ? 'company' : 'companies'}
                            </button>
                        </div>
                    </>
                }
            >
                <div>
                    <label htmlFor='companies-filter-search' className={labelCls}>
                        Search by keyword
                    </label>
                    <SearchField
                        id='companies-filter-search'
                        value={draftFilters.search}
                        onChange={(search) => setDraftFilters((f) => ({ ...f, search }))}
                        placeholder='Search companies…'
                        ariaLabel='Search companies'
                    />
                </div>

                <div role='group' aria-labelledby='companies-filter-quick-label'>
                    <span id='companies-filter-quick-label' className={labelCls}>
                        Quick filters
                    </span>
                    <div className='flex flex-wrap gap-2'>
                        <button
                            type='button'
                            onClick={() => setDraftFilters((f) => ({ ...f, remote: !f.remote }))}
                            className={pill(draftFilters.remote)}
                            aria-pressed={draftFilters.remote}
                        >
                            Remote
                        </button>
                        <button
                            type='button'
                            onClick={() => setDraftFilters((f) => ({ ...f, salary: !f.salary }))}
                            className={pill(draftFilters.salary)}
                            aria-pressed={draftFilters.salary}
                        >
                            Has salary
                        </button>
                    </div>
                </div>

                <div role='group' aria-labelledby='companies-filter-posted-label'>
                    <span id='companies-filter-posted-label' className={labelCls}>
                        Posted within
                    </span>
                    <div className='flex flex-wrap gap-2'>
                        {POSTED_OPTIONS.map((option) => (
                            <button
                                key={option.label}
                                type='button'
                                onClick={() => setDraftFilters((f) => ({ ...f, fresh: option.value }))}
                                className={pill(draftFilters.fresh === option.value)}
                                aria-pressed={draftFilters.fresh === option.value}
                            >
                                {option.label}
                            </button>
                        ))}
                    </div>
                </div>

                <div className='space-y-3'>
                    <span className={labelCls}>Details</span>
                    <div className='space-y-2'>
                        <div>
                            <label htmlFor='companies-filter-location' className='mb-1 block text-[12px] text-[var(--ink-soft)]'>
                                Location
                            </label>
                            <PillInput
                                id='companies-filter-location'
                                value={draftFilters.loc}
                                onChange={(loc) => setDraftFilters((f) => ({ ...f, loc }))}
                                placeholder='Location…'
                                ariaLabel='Location'
                            />
                        </div>
                        <div>
                            <label htmlFor='companies-filter-department' className='mb-1 block text-[12px] text-[var(--ink-soft)]'>
                                Department
                            </label>
                            <PillInput
                                id='companies-filter-department'
                                value={draftFilters.dept}
                                onChange={(dept) => setDraftFilters((f) => ({ ...f, dept }))}
                                placeholder='Dept…'
                                ariaLabel='Department'
                            />
                        </div>
                        <div>
                            <label htmlFor='companies-filter-team' className='mb-1 block text-[12px] text-[var(--ink-soft)]'>
                                Team
                            </label>
                            <PillInput
                                id='companies-filter-team'
                                value={draftFilters.team}
                                onChange={(team) => setDraftFilters((f) => ({ ...f, team }))}
                                placeholder='Team…'
                                ariaLabel='Team'
                            />
                        </div>
                    </div>
                </div>
            </FilterModal>
        </div>
    )
}
