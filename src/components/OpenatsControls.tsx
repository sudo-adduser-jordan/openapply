import { useMemo, useState } from 'react'
import {
    cancelOpenatsCollection,
    dropJobs,
    dumpOpenats,
    pauseOpenatsCollection,
    resumeOpenatsCollection,
    startOpenatsCollection,
    validateJobs,
    verifyDiscoverySources,
} from '@/lib/backend'
import { useOpenatsCollections } from '@/hooks/useOpenatsCollections'
import { useOpenatsProgress } from '@/hooks/useOpenatsProgress'
import type { SqliteTableRow, WatchlistCategory } from '@/types'
import { isImeComposing } from '@/lib/keyboard'
import { CollectionProgress } from './CollectionProgress'
import { ConfirmDialog } from './ConfirmDialog'

function errorMessage(error: unknown): string {
    if (typeof error === 'string') return error
    if (error instanceof Error) return error.message
    return 'Unknown error'
}

interface CompanyOption {
    key: string
    name: string
    value: string
    nameLower: string
    slugLower: string
    detail: string
}

interface WatchlistOption {
    key: string
    id: string
    label: string
    detail: string
    search: string
}

const MAX_SUGGESTIONS = 12

export function OpenatsControls({
    onDataChanged,
    companies = [],
    watchlists = [],
}: {
    onDataChanged?: () => void
    companies?: SqliteTableRow[]
    watchlists?: WatchlistCategory[]
} = {}) {
    const progress = useOpenatsProgress()
    const { collections, applySnapshot } = useOpenatsCollections()
    const [companyQuery, setCompanyQuery] = useState('')
    const [selectedCompany, setSelectedCompany] = useState<CompanyOption | null>(null)
    const [companyListOpen, setCompanyListOpen] = useState(false)
    const [activeCompanyIndex, setActiveCompanyIndex] = useState(-1)
    const [watchlistQuery, setWatchlistQuery] = useState('')
    const [selectedWatchlist, setSelectedWatchlist] = useState<WatchlistOption | null>(null)
    const [watchlistListOpen, setWatchlistListOpen] = useState(false)
    const [activeWatchlistIndex, setActiveWatchlistIndex] = useState(-1)
    const [message, setMessage] = useState<string | null>(null)
    const [busy, setBusy] = useState(false)
    const [adding, setAdding] = useState(false)
    const [controlBusy, setControlBusy] = useState(false)
    const [dropConfirmOpen, setDropConfirmOpen] = useState(false)

    const companyDirectory = useMemo(() => {
        const seen = new Set<string>()
        const options: CompanyOption[] = []
        for (const row of companies) {
            const name = (row.name ?? '').trim()
            const slug = (row.slug ?? '').trim()
            if (!name && !slug) continue
            const displayName = name || slug
            const nameLower = displayName.toLowerCase()
            const slugLower = slug.toLowerCase()
            const key = `${nameLower}\u0000${slugLower}`
            if (seen.has(key)) continue
            seen.add(key)
            const ats = (row.ats ?? '').trim()
            const detail = [slug && slugLower !== nameLower ? slug : '', ats].filter(Boolean).join(' · ')
            options.push({
                key: `${key}\u0000${ats}`,
                name: displayName,
                value: slug || displayName,
                nameLower,
                slugLower,
                detail,
            })
        }
        return options.sort((a, b) => a.nameLower.localeCompare(b.nameLower))
    }, [companies])

    const companySuggestions = useMemo(() => {
        const query = companyQuery.trim().toLowerCase()
        if (!query || selectedCompany) return []
        const prefixMatches: CompanyOption[] = []
        const otherMatches: CompanyOption[] = []
        for (const option of companyDirectory) {
            const startsWith = option.nameLower.startsWith(query) || option.slugLower.startsWith(query)
            const includes = !startsWith && (option.nameLower.includes(query) || option.slugLower.includes(query))
            if (!startsWith && !includes) continue
            if (startsWith) {
                prefixMatches.push(option)
                if (prefixMatches.length >= MAX_SUGGESTIONS) break
            } else {
                otherMatches.push(option)
            }
        }
        return [...prefixMatches, ...otherMatches].slice(0, MAX_SUGGESTIONS)
    }, [companyDirectory, companyQuery, selectedCompany])

    const showCompanyList =
        companyListOpen && !selectedCompany && companyQuery.trim().length > 0 && companies.length > 0

    function handleCompanyInput(value: string) {
        setCompanyQuery(value)
        setSelectedCompany(null)
        setActiveCompanyIndex(-1)
        setCompanyListOpen(value.trim().length > 0)
    }

    function selectCompany(option: CompanyOption) {
        setCompanyQuery(option.name)
        setSelectedCompany(option)
        setCompanyListOpen(false)
        setActiveCompanyIndex(-1)
    }

    function handleCompanyKeyDown(event: React.KeyboardEvent<HTMLInputElement>) {
        if (event.key === 'ArrowDown') {
            if (!showCompanyList) {
                setCompanyListOpen(true)
                return
            }
            event.preventDefault()
            if (companySuggestions.length === 0) return
            setActiveCompanyIndex((index) => (index + 1) % companySuggestions.length)
        } else if (event.key === 'ArrowUp') {
            if (!showCompanyList || companySuggestions.length === 0) return
            event.preventDefault()
            setActiveCompanyIndex((index) =>
                index <= 0 ? companySuggestions.length - 1 : index - 1,
            )
        } else if (event.key === 'Enter') {
            if (!showCompanyList || companySuggestions.length === 0) return
            event.preventDefault()
            if (isImeComposing(event)) return
            const index = activeCompanyIndex >= 0 ? activeCompanyIndex : 0
            selectCompany(companySuggestions[index])
        } else if (event.key === 'Escape') {
            setCompanyListOpen(false)
            setActiveCompanyIndex(-1)
        }
    }

    const watchlistDirectory = useMemo(() => {
        const options: WatchlistOption[] = []
        const seen = new Set<string>()
        for (const category of watchlists) {
            const id = (category.id ?? '').trim()
            const label = (category.name ?? '').trim() || id
            if (!id || !label) continue
            const key = `${id.toLowerCase()}\u0000${label.toLowerCase()}`
            if (seen.has(key)) continue
            seen.add(key)
            const companyCount = Array.isArray(category.companies) ? category.companies.length : category.totalJobs ?? 0
            options.push({
                key: `${key}\u0000${category.source ?? ''}`,
                id,
                label,
                detail: `${companyCount.toLocaleString()} companies`,
                search: [id, label, category.description, category.source].filter(Boolean).join(' ').toLowerCase(),
            })
        }
        return options.sort((a, b) => a.label.localeCompare(b.label))
    }, [watchlists])

    const watchlistSuggestions = useMemo(() => {
        const query = watchlistQuery.trim().toLowerCase()
        if (!query || selectedWatchlist) return []
        const prefixMatches: WatchlistOption[] = []
        const otherMatches: WatchlistOption[] = []
        for (const option of watchlistDirectory) {
            const startsWith = option.label.toLowerCase().startsWith(query) || option.id.toLowerCase().startsWith(query)
            const includes = !startsWith && option.search.includes(query)
            if (!startsWith && !includes) continue
            if (startsWith) {
                prefixMatches.push(option)
                if (prefixMatches.length >= MAX_SUGGESTIONS) break
            } else {
                otherMatches.push(option)
            }
        }
        return [...prefixMatches, ...otherMatches].slice(0, MAX_SUGGESTIONS)
    }, [watchlistDirectory, watchlistQuery, selectedWatchlist])

    const showWatchlistList =
        watchlistListOpen && !selectedWatchlist && watchlistQuery.trim().length > 0 && watchlistDirectory.length > 0

    function handleWatchlistInput(value: string) {
        setWatchlistQuery(value)
        setSelectedWatchlist(null)
        setActiveWatchlistIndex(-1)
        setWatchlistListOpen(value.trim().length > 0)
    }

    function selectWatchlist(option: WatchlistOption) {
        setWatchlistQuery(option.label)
        setSelectedWatchlist(option)
        setWatchlistListOpen(false)
        setActiveWatchlistIndex(-1)
    }

    function handleWatchlistKeyDown(event: React.KeyboardEvent<HTMLInputElement>) {
        if (event.key === 'ArrowDown') {
            if (!showWatchlistList) {
                setWatchlistListOpen(true)
                return
            }
            event.preventDefault()
            if (watchlistSuggestions.length === 0) return
            setActiveWatchlistIndex((index) => (index + 1) % watchlistSuggestions.length)
        } else if (event.key === 'ArrowUp') {
            if (!showWatchlistList || watchlistSuggestions.length === 0) return
            event.preventDefault()
            setActiveWatchlistIndex((index) =>
                index <= 0 ? watchlistSuggestions.length - 1 : index - 1,
            )
        } else if (event.key === 'Enter') {
            if (!showWatchlistList || watchlistSuggestions.length === 0) return
            event.preventDefault()
            if (isImeComposing(event)) return
            const index = activeWatchlistIndex >= 0 ? activeWatchlistIndex : 0
            selectWatchlist(watchlistSuggestions[index])
        } else if (event.key === 'Escape') {
            setWatchlistListOpen(false)
            setActiveWatchlistIndex(-1)
        }
    }

    const activeJobs = useMemo(() => collections?.active ?? [], [collections?.active])
    const queuedJobs = useMemo(() => collections?.queued ?? [], [collections?.queued])
    const collectionActive =
        activeJobs.length > 0 || queuedJobs.length > 0 || Boolean(progress && !progress.done)
    const runningActive = activeJobs.length > 0 || Boolean(progress && !progress.done)
    const paused =
        activeJobs.length > 0
            ? activeJobs.every((job) => job.paused)
            : Boolean(progress?.paused) && !progress?.done

    const activeKeys = useMemo(() => new Set(activeJobs.map((job) => job.key)), [activeJobs])
    const queuedKeys = useMemo(() => new Set(queuedJobs.map((job) => job.key)), [queuedJobs])
    const allRunning = activeKeys.has('all')
    const allQueued = queuedKeys.has('all')
    const companyKey = selectedCompany ? `company:${selectedCompany.value.toLowerCase()}` : null
    const companyRunning = companyKey ? activeKeys.has(companyKey) : false
    const companyQueued = companyKey ? queuedKeys.has(companyKey) : false
    const companyBusy = companyRunning || companyQueued
    const watchlistKey = selectedWatchlist ? `watchlist:${selectedWatchlist.id.toLowerCase()}` : null
    const watchlistRunning = watchlistKey ? activeKeys.has(watchlistKey) : false
    const watchlistQueued = watchlistKey ? queuedKeys.has(watchlistKey) : false
    const watchlistBusy = watchlistRunning || watchlistQueued

    async function togglePause() {
        setControlBusy(true)
        setMessage(null)
        try {
            const changed = paused ? await resumeOpenatsCollection() : await pauseOpenatsCollection()
            if (!changed) setMessage('No collection is running.')
        } catch (error) {
            setMessage(errorMessage(error))
        } finally {
            setControlBusy(false)
        }
    }

    async function cancelCollection() {
        setControlBusy(true)
        setMessage(null)
        try {
            const cancelled = await cancelOpenatsCollection()
            if (!cancelled) setMessage('No collection is running.')
        } catch (error) {
            setMessage(errorMessage(error))
        } finally {
            setControlBusy(false)
        }
    }

    async function removeQueuedJob(jobId: number, label: string) {
        setControlBusy(true)
        setMessage(null)
        try {
            const cancelled = await cancelOpenatsCollection(jobId)
            if (!cancelled) setMessage(`${label} is no longer queued.`)
        } catch (error) {
            setMessage(errorMessage(error))
        } finally {
            setControlBusy(false)
        }
    }

    async function startCollectionJob(kind: 'all' | 'company' | 'watchlist', targets: string[] = []) {
        setAdding(true)
        setMessage(null)
        try {
            const snapshot = await startOpenatsCollection(kind, targets)
            applySnapshot(snapshot)
            if (kind === 'company') {
                setCompanyQuery('')
                setSelectedCompany(null)
                setCompanyListOpen(false)
                setActiveCompanyIndex(-1)
            } else if (kind === 'watchlist') {
                setWatchlistQuery('')
                setSelectedWatchlist(null)
                setWatchlistListOpen(false)
                setActiveWatchlistIndex(-1)
            }
        } catch (error) {
            setMessage(errorMessage(error))
        } finally {
            setAdding(false)
        }
    }

    async function dropAllJobs() {
        setDropConfirmOpen(false)
        setBusy(true)
        setMessage(null)
        try {
            const removed = await dropJobs()
            onDataChanged?.()
            setMessage(`Dropped ${removed.toLocaleString()} jobs`)
        } catch (error) {
            setMessage(errorMessage(error))
        } finally {
            setBusy(false)
        }
    }

    async function runAction(action: () => Promise<unknown>, label: string) {
        setBusy(true)
        setMessage(null)
        try {
            const result = await action()
            if (result && typeof result === 'object' && 'total_companies' in result) {
                onDataChanged?.()
            } else {
                setMessage(`${label} complete`)
            }
        } catch (error) {
            setMessage(errorMessage(error))
        } finally {
            setBusy(false)
        }
    }

    return (
        <section className='mb-12 rounded-xl border border-[var(--line)] bg-[var(--paper)] p-5'>
            <div className='mb-4 flex flex-wrap items-center justify-between gap-3'>
                <div>
                    <h2 className='text-lg font-semibold'>Collection</h2>
                </div>
                <div className='flex items-center gap-2'>
                    {collectionActive && (
                        <>
                            {runningActive && (
                                <button
                                    type='button'
                                    disabled={controlBusy}
                                    onClick={togglePause}
                                    aria-label={paused ? 'Resume collection' : 'Pause collection'}
                                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                                >
                                    {paused ? 'Resume' : 'Pause'}
                                </button>
                            )}
                            <button
                                type='button'
                                disabled={controlBusy}
                                onClick={cancelCollection}
                                className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                            >
                                Cancel
                            </button>
                        </>
                    )}
                </div>
            </div>

            <div className='flex flex-wrap items-center gap-2'>
                <button
                    type='button'
                    disabled={allRunning || allQueued || adding}
                    title={
                        allRunning
                            ? 'All companies are already running'
                            : allQueued
                              ? 'All companies are already queued'
                              : undefined
                    }
                    onClick={() => startCollectionJob('all')}
                    className='rounded-md bg-[var(--ink)] px-3 py-1.5 text-xs font-semibold text-[var(--bg)] disabled:opacity-50'
                >
                    Collect all
                </button>
                <div className='relative'>
                    <input
                        value={companyQuery}
                        onChange={(event) => handleCompanyInput(event.target.value)}
                        onKeyDown={handleCompanyKeyDown}
                        onFocus={() => {
                            if (!selectedCompany && companyQuery.trim()) setCompanyListOpen(true)
                        }}
                        onBlur={() => {
                            setCompanyListOpen(false)
                            setActiveCompanyIndex(-1)
                        }}
                        role='combobox'
                        aria-label='Company'
                        aria-autocomplete='list'
                        aria-expanded={showCompanyList}
                        aria-controls='company-suggestions'
                        aria-activedescendant={
                            showCompanyList && activeCompanyIndex >= 0
                                ? `company-suggestion-${activeCompanyIndex}`
                                : undefined
                        }
                        autoComplete='off'
                        spellCheck={false}
                        placeholder='company slug or name'
                        className='rounded-md border border-[var(--line-strong)] bg-transparent px-2.5 py-1.5 text-xs'
                    />
                    {showCompanyList && (
                        <ul
                            id='company-suggestions'
                            role='listbox'
                            className='absolute left-0 top-full z-50 mt-1 max-h-64 w-80 max-w-[80vw] overflow-y-auto rounded-md border border-[var(--line-strong)] bg-[var(--paper)] p-1 shadow-lg'
                        >
                            {companySuggestions.length === 0 ? (
                                <li className='px-2.5 py-1.5 text-xs text-[var(--ink-mute)]'>No matching companies</li>
                            ) : (
                                companySuggestions.map((option, index) => (
                                    <li
                                        key={option.key}
                                        id={`company-suggestion-${index}`}
                                        role='option'
                                        aria-selected={index === activeCompanyIndex}
                                        onMouseDown={(event) => event.preventDefault()}
                                        onMouseEnter={() => setActiveCompanyIndex(index)}
                                        onClick={() => selectCompany(option)}
                                        className={`flex min-h-11 cursor-pointer flex-col justify-center rounded px-2.5 py-1.5 text-xs sm:min-h-0 ${
                                            index === activeCompanyIndex
                                                ? 'bg-[var(--paper-3)] text-[var(--ink)]'
                                                : 'text-[var(--ink-soft)] hover:bg-[var(--paper-3)] hover:text-[var(--ink)]'
                                        }`}
                                    >
                                        <span className='block font-medium'>{option.name}</span>
                                        {option.detail && (
                                            <span className='block text-[11px] text-[var(--ink-mute)]'>{option.detail}</span>
                                        )}
                                    </li>
                                ))
                            )}
                        </ul>
                    )}
                </div>
                <button
                    type='button'
                    disabled={!selectedCompany || companyBusy || adding}
                    aria-label='Collect company'
                    title={
                        companyRunning
                            ? 'Company is already running'
                            : companyQueued
                              ? 'Company is already queued'
                              : undefined
                    }
                    onClick={() => {
                        if (!selectedCompany) return
                        startCollectionJob('company', [selectedCompany.value])
                    }}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Collect
                </button>
                <div className='relative'>
                    <input
                        value={watchlistQuery}
                        onChange={(event) => handleWatchlistInput(event.target.value)}
                        onKeyDown={handleWatchlistKeyDown}
                        onFocus={() => {
                            if (!selectedWatchlist && watchlistQuery.trim()) setWatchlistListOpen(true)
                        }}
                        onBlur={() => {
                            setWatchlistListOpen(false)
                            setActiveWatchlistIndex(-1)
                        }}
                        role='combobox'
                        aria-label='Watchlist'
                        aria-autocomplete='list'
                        aria-expanded={showWatchlistList}
                        aria-controls='watchlist-suggestions'
                        aria-activedescendant={
                            showWatchlistList && activeWatchlistIndex >= 0
                                ? `watchlist-suggestion-${activeWatchlistIndex}`
                                : undefined
                        }
                        autoComplete='off'
                        spellCheck={false}
                        placeholder='search watchlists'
                        className='rounded-md border border-[var(--line-strong)] bg-transparent px-2.5 py-1.5 text-xs'
                    />
                    {showWatchlistList && (
                        <ul
                            id='watchlist-suggestions'
                            role='listbox'
                            className='absolute left-0 top-full z-50 mt-1 max-h-64 w-72 max-w-[80vw] overflow-y-auto rounded-md border border-[var(--line-strong)] bg-[var(--paper)] p-1 shadow-lg'
                        >
                            {watchlistSuggestions.length === 0 ? (
                                <li className='px-2.5 py-1.5 text-xs text-[var(--ink-mute)]'>No matching watchlists</li>
                            ) : (
                                watchlistSuggestions.map((option, index) => (
                                    <li
                                        key={option.key}
                                        id={`watchlist-suggestion-${index}`}
                                        role='option'
                                        aria-selected={index === activeWatchlistIndex}
                                        onMouseDown={(event) => event.preventDefault()}
                                        onMouseEnter={() => setActiveWatchlistIndex(index)}
                                        onClick={() => selectWatchlist(option)}
                                        className={`flex min-h-11 cursor-pointer flex-col justify-center rounded px-2.5 py-1.5 text-xs sm:min-h-0 ${
                                            index === activeWatchlistIndex
                                                ? 'bg-[var(--paper-3)] text-[var(--ink)]'
                                                : 'text-[var(--ink-soft)] hover:bg-[var(--paper-3)] hover:text-[var(--ink)]'
                                        }`}
                                    >
                                        <span className='block font-medium'>{option.label}</span>
                                        <span className='block text-[11px] text-[var(--ink-mute)]'>{option.detail}</span>
                                    </li>
                                ))
                            )}
                        </ul>
                    )}
                </div>
                <button
                    type='button'
                    disabled={!selectedWatchlist || watchlistBusy || adding}
                    aria-label='Collect watchlist'
                    title={
                        watchlistRunning
                            ? 'Watchlist is already running'
                            : watchlistQueued
                              ? 'Watchlist is already queued'
                              : undefined
                    }
                    onClick={() => {
                        if (!selectedWatchlist) return
                        startCollectionJob('watchlist', [selectedWatchlist.id])
                    }}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Collect
                </button>
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => runAction(() => verifyDiscoverySources(true, false), 'Verify')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Verify sources
                </button>
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => runAction(() => validateJobs(16, true), 'Validate jobs')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Validate jobs
                </button>
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => runAction(() => dumpOpenats('recent'), 'Dump recent')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Dump recent
                </button>
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => setDropConfirmOpen(true)}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Drop jobs
                </button>
            </div>

            {activeJobs.length === 0 && progress && !progress.done && (
                <CollectionProgress progress={progress} active={collectionActive} className='mt-4' />
            )}
            {activeJobs.length > 0 && (
                <div className='mt-4 rounded-lg border border-[var(--line)] bg-[var(--paper-2)] p-4'>
                    <div className='flex flex-wrap items-center justify-between gap-2'>
                        <h3 className='text-sm font-medium text-[var(--ink)]'>Running collection</h3>
                        <span className='text-xs text-[var(--ink-mute)]'>1 running</span>
                    </div>
                    {activeJobs.map((job) => (
                        <div key={job.id} className='mt-3'>
                            <p className='text-xs text-[var(--ink-soft)]'>
                                <span className='mr-2 font-medium text-[var(--brand)]'>
                                    {job.paused ? 'Paused' : 'Running'}
                                </span>
                                {job.label}
                            </p>
                            <CollectionProgress
                                progress={job.progress}
                                active={!job.progress.done}
                                className='mt-2'
                            />
                        </div>
                    ))}
                </div>
            )}
            {queuedJobs.length > 0 && (
                <div className='mt-3 rounded-lg border border-[var(--line)] bg-[var(--paper-2)] p-4'>
                    <div className='flex flex-wrap items-center justify-between gap-2'>
                        <h3 className='text-sm font-medium text-[var(--ink)]'>Queued collections</h3>
                        <span className='text-xs text-[var(--ink-mute)]'>{queuedJobs.length} queued</span>
                    </div>
                    <ol className='mt-2 space-y-1'>
                        {queuedJobs.map((job, index) => (
                            <li
                                key={job.id}
                                className='flex items-center justify-between gap-3 text-xs text-[var(--ink-soft)]'
                            >
                                <span className='min-w-0 truncate'>
                                    <span className='mr-2 tabular-nums text-[var(--ink-mute)]'>
                                        {index + 1}.
                                    </span>
                                    {job.label}
                                </span>
                                <button
                                    type='button'
                                    disabled={controlBusy}
                                    onClick={() => removeQueuedJob(job.id, job.label)}
                                    aria-label={`Remove ${job.label} from queue`}
                                    className='min-h-11 shrink-0 rounded-md border border-[var(--line-strong)] px-2.5 text-[11px] font-medium disabled:opacity-50 sm:min-h-0 sm:py-1'
                                >
                                    Remove
                                </button>
                            </li>
                        ))}
                    </ol>
                </div>
            )}
            {collections?.last_finished && (
                <p className='mt-2 text-xs text-[var(--ink-soft)]'>
                    Last run: {collections.last_finished.label} · {collections.last_finished.status}
                    {collections.last_finished.summary &&
                        ` · ${collections.last_finished.summary.jobs_persisted} persisted · ${collections.last_finished.summary.failures} failures · ${collections.last_finished.summary.duration_ms}ms`}
                    {collections.last_finished.error && ` · ${collections.last_finished.error}`}
                </p>
            )}
            {message && <p className='mt-2 text-xs text-[var(--ink-soft)]'>{message}</p>}
            <ConfirmDialog
                open={dropConfirmOpen}
                onConfirm={dropAllJobs}
                onCancel={() => setDropConfirmOpen(false)}
                message='Drop all jobs? This deletes every collected job from the database.'
                confirmLabel='Drop jobs'
            />
        </section>
    )
}
