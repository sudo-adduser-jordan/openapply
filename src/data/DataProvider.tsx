import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'
import { listen } from '@tauri-apps/api/event'
import { loadAts, loadCompanies, loadJobs, loadWatchlists } from '@/lib/backend'
import { IS_STATIC_PARQUET } from '@/lib/data-source'
import type { JobMarker, OpenatsProgress, SqliteTableRow, WatchlistCategory } from '@/types'
import { selectRecentJobs } from '@/utils/jobs'

export interface Resource<T> {
    data: T | null
    loading: boolean
    error: string | null
    retry: () => void
}

interface DataContextValue {
    jobs: Resource<JobMarker[]>
    watchlists: Resource<WatchlistCategory[]>
    companies: Resource<SqliteTableRow[]>
    ats: Resource<SqliteTableRow[]>
}

const DataContext = createContext<DataContextValue | null>(null)

function errorMessage(error: unknown): string {
    if (typeof error === 'string') return error
    if (error instanceof Error) return error.message
    return 'Failed to load data'
}

function useResource<T>(loader: () => Promise<T>): Resource<T> {
    const [attempt, setAttempt] = useState(0)
    const [state, setState] = useState<{ data: T | null; loading: boolean; error: string | null }>({
        data: null,
        loading: true,
        error: null,
    })

    useEffect(() => {
        let cancelled = false
        loader()
            .then((data) => {
                if (!cancelled) setState({ data, loading: false, error: null })
            })
            .catch((error: unknown) => {
                if (!cancelled) setState((previous) => ({ ...previous, loading: false, error: errorMessage(error) }))
            })
        return () => {
            cancelled = true
        }
    }, [loader, attempt])

    const retry = useCallback(() => {
        setState((previous) => ({ ...previous, loading: true, error: null }))
        setAttempt((value) => value + 1)
    }, [])

    return { ...state, retry }
}

const PROGRESS_REFRESH_MS = 750

export function DataProvider({ children }: { children: ReactNode }) {
    const jobsLoader = useCallback(async () => selectRecentJobs(await loadJobs()), [])
    const watchlistsLoader = useCallback(() => loadWatchlists(), [])
    const companiesLoader = useCallback(() => loadCompanies(), [])
    const atsLoader = useCallback(() => loadAts(), [])
    const jobs = useResource(jobsLoader)
    const watchlists = useResource(watchlistsLoader)
    const companies = useResource(companiesLoader)
    const ats = useResource(atsLoader)

    useEffect(() => {
        if (IS_STATIC_PARQUET) return
        let cancelled = false
        let unlisten: (() => void) | undefined
        let refreshTimer: ReturnType<typeof setTimeout> | null = null
        let lastRefreshAt = 0
        let lastPersisted = -1
        let previousDone = false

        const scheduleJobsRefresh = () => {
            if (refreshTimer !== null) return
            const delay = Math.max(0, PROGRESS_REFRESH_MS - (Date.now() - lastRefreshAt))
            refreshTimer = setTimeout(() => {
                refreshTimer = null
                lastRefreshAt = Date.now()
                jobs.retry()
            }, delay)
        }

        listen<OpenatsProgress>('openats-progress', (event) => {
            if (cancelled) return
            const progress = event.payload
            if (!progress) return
            const persisted = progress.jobs_persisted ?? 0
            const done = Boolean(progress.done)
            if ((previousDone && !done) || (!done && progress.processed === 0 && persisted === 0)) {
                lastPersisted = 0
            }
            previousDone = done
            if (persisted > lastPersisted) {
                lastPersisted = persisted
                if (persisted > 0) scheduleJobsRefresh()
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
            if (refreshTimer !== null) clearTimeout(refreshTimer)
        }
    }, [jobs.retry])

    const value = useMemo(
        () => ({ jobs, watchlists, companies, ats }),
        [jobs, watchlists, companies, ats],
    )

    return <DataContext.Provider value={value}>{children}</DataContext.Provider>
}

export function useData(): DataContextValue {
    const value = useContext(DataContext)
    if (!value) throw new Error('useData must be used inside DataProvider')
    return value
}
