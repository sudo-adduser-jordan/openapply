import { useCallback, useEffect, useMemo, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import {
    cancelOpenatsCollection,
    collectAll,
    collectCompany,
    pauseOpenatsCollection,
    resumeOpenatsCollection,
    dumpOpenats,
    getOpenatsStatus,
    loadOpenatsDatabase,
    validateJobs,
    verifyDiscoverySources,
} from '@/lib/backend'
import type { OpenatsPipelineSummary, OpenatsProgress, OpenatsStatus, SqliteTableRow } from '@/types'
import { CollectionProgress } from './CollectionProgress'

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

const MAX_SUGGESTIONS = 12

export function OpenatsControls({
    onDataChanged,
    companies = [],
}: { onDataChanged?: () => void; companies?: SqliteTableRow[] } = {}) {
    const [status, setStatus] = useState<OpenatsStatus | null>(null)
    const [progress, setProgress] = useState<OpenatsProgress | null>(null)
    const [summary, setSummary] = useState<OpenatsPipelineSummary | null>(null)
    const [companyQuery, setCompanyQuery] = useState('')
    const [selectedCompany, setSelectedCompany] = useState<CompanyOption | null>(null)
    const [companyListOpen, setCompanyListOpen] = useState(false)
    const [activeCompanyIndex, setActiveCompanyIndex] = useState(-1)
    const [message, setMessage] = useState<string | null>(null)
    const [busy, setBusy] = useState(false)
    const [collecting, setCollecting] = useState(false)
    const [controlBusy, setControlBusy] = useState(false)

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
            const index = activeCompanyIndex >= 0 ? activeCompanyIndex : 0
            selectCompany(companySuggestions[index])
        } else if (event.key === 'Escape') {
            setCompanyListOpen(false)
            setActiveCompanyIndex(-1)
        }
    }

    const refresh = useCallback(async () => {
        try {
            setStatus(await getOpenatsStatus())
        } catch (error) {
            setMessage(errorMessage(error))
        }
    }, [])

    useEffect(() => {
        void refresh()
        let cancelled = false
        let unlisten: (() => void) | undefined
        let statusTimer: ReturnType<typeof setTimeout> | null = null
        listen<OpenatsProgress>('openats-progress', (event) => {
            if (cancelled) return
            const payload = event.payload
            setProgress(payload)
            if (payload.done) {
                void refresh()
                return
            }
            if (statusTimer === null) {
                statusTimer = setTimeout(() => {
                    statusTimer = null
                    void refresh()
                }, 1000)
            }
        })
            .then((fn) => {
                if (cancelled) fn()
                else unlisten = fn
            })
            .catch(() => undefined)
        return () => {
            cancelled = true
            unlisten?.()
            if (statusTimer !== null) clearTimeout(statusTimer)
        }
    }, [refresh])

    const collectionActive = collecting || Boolean(progress && !progress.done)
    const paused = Boolean(progress?.paused) && !progress?.done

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

    async function runAction(action: () => Promise<unknown>, label: string, isCollection = false) {
        setBusy(true)
        setMessage(null)
        if (isCollection) {
            setCollecting(true)
            setProgress(null)
        }
        try {
            const result = await action()
            if (result && typeof result === 'object' && 'total_companies' in result) {
                setSummary(result as OpenatsPipelineSummary)
                onDataChanged?.()
            } else {
                setMessage(`${label} complete`)
            }
            await refresh()
        } catch (error) {
            setMessage(errorMessage(error))
        } finally {
            setBusy(false)
            if (isCollection) setCollecting(false)
        }
    }

    return (
        <section className='mb-12 rounded-xl border border-[var(--line)] bg-[var(--paper)] p-5'>
            <div className='mb-4 flex flex-wrap items-center justify-between gap-3'>
                <div>
                    <h2 className='text-lg font-semibold'>Local collection</h2>
                    <p className='text-xs text-[var(--muted)]'>
                        {status
                            ? `${status.preview.companyCount.toLocaleString()} companies · ${(status.preview.atsCount ?? 0).toLocaleString()} ats · ${status.preview.jobCount.toLocaleString()} jobs · ${status.preview.watchlists.length} watchlists`
                            : 'Loading local openats status…'}
                    </p>
                </div>
                <div className='flex items-center gap-2'>
                    {collectionActive && (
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
                        disabled={!collectionActive || controlBusy}
                        onClick={cancelCollection}
                        className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                    >
                        Cancel
                    </button>
                </div>
            </div>

            <div className='flex flex-wrap items-center gap-2'>
                <button
                    type='button'
                    disabled={busy || collectionActive}
                    onClick={() =>
                        runAction(
                            () => collectAll({ concurrent: false, includeDescriptions: true }),
                            'Start data collection',
                            true,
                        )
                    }
                    className='rounded-md bg-[var(--ink)] px-3 py-1.5 text-xs font-semibold text-[var(--bg)] disabled:opacity-50'
                >
                    Start data collection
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
                                        className={`cursor-pointer rounded px-2.5 py-1.5 text-xs ${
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
                    disabled={busy || collectionActive || !selectedCompany}
                    onClick={() => {
                        if (!selectedCompany) return
                        runAction(
                            () => collectCompany([selectedCompany.value], { concurrent: false }),
                            'Collect company',
                            true,
                        )
                    }}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Collect company
                </button>
                <button
                    type='button'
                    disabled={busy || collectionActive}
                    onClick={() => runAction(() => verifyDiscoverySources(true, false), 'Verify')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Verify sources
                </button>
                <button
                    type='button'
                    disabled={busy || collectionActive}
                    onClick={() => runAction(() => validateJobs(16, true), 'Validate jobs')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Validate jobs
                </button>
                <button
                    type='button'
                    disabled={busy || collectionActive}
                    onClick={() => runAction(() => dumpOpenats('recent'), 'Dump recent')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Dump recent
                </button>
                <button
                    type='button'
                    disabled={busy || collectionActive}
                    onClick={() => runAction(loadOpenatsDatabase, 'Load seed data')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Load seed data
                </button>
            </div>

            {collectionActive && (
                <CollectionProgress progress={progress} active={collectionActive} className='mt-4' />
            )}
            {summary && (
                <p className='mt-2 text-xs text-[var(--ink-soft)]'>
                    Last run: {summary.jobs_persisted} persisted · {summary.failures} failures · {summary.duration_ms}ms
                    {summary.cancelled ? ' · cancelled' : ''}
                </p>
            )}
            {message && <p className='mt-2 text-xs text-[var(--ink-soft)]'>{message}</p>}
        </section>
    )
}
