import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { listen } from '@tauri-apps/api/event'
import {
    loadAts,
    loadCompanies,
    loadJobs,
    loadWatchlists,
    pauseOpenatsForBackground,
    resumeOpenatsFromBackground,
} from '@/lib/backend'
import { IS_STATIC_PARQUET } from '@/lib/data-source'
import { logError } from '@/lib/logger'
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

function useResource<T>(loader: () => Promise<T>, resource: string): Resource<T> {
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
                if (!cancelled) {
                    logError('data_load_failed', error, { operation: 'load_resource', resource })
                    setState((previous) => ({ ...previous, loading: false, error: errorMessage(error) }))
                }
            })
        return () => {
            cancelled = true
        }
    }, [loader, attempt, resource])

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
    const jobs = useResource(jobsLoader, 'jobs')
    const watchlists = useResource(watchlistsLoader, 'watchlists')
    const companies = useResource(companiesLoader, 'companies')
    const ats = useResource(atsLoader, 'ats')

    const jobsLoadingRef = useRef(jobs.loading)
    const retryJobs = jobs.retry

    useEffect(() => {
        jobsLoadingRef.current = jobs.loading
    }, [jobs.loading])

    useEffect(() => {
        if (IS_STATIC_PARQUET) return
        let cancelled = false
        let unlisten: (() => void) | undefined
        let refreshTimer: ReturnType<typeof setTimeout> | null = null
        let lastRefreshAt = 0
        const persistedByJob = new Map<number, number>()

        const scheduleJobsRefresh = () => {
            if (refreshTimer !== null) return
            const delay = Math.max(0, PROGRESS_REFRESH_MS - (Date.now() - lastRefreshAt))
            refreshTimer = setTimeout(() => {
                refreshTimer = null
                if (jobsLoadingRef.current) {
                    scheduleJobsRefresh()
                    return
                }
                lastRefreshAt = Date.now()
                retryJobs()
            }, delay)
        }

        listen<OpenatsProgress>('openats-progress', (event) => {
            if (cancelled) return
            const progress = event.payload
            if (!progress) return
            const persisted = progress.jobs_persisted ?? 0
            const jobId = progress.job_id ?? 0
            const previous = persistedByJob.get(jobId)
            if (previous === undefined) {
                persistedByJob.set(jobId, persisted)
                if (persisted > 0) scheduleJobsRefresh()
                return
            }
            if (persisted > previous) {
                persistedByJob.set(jobId, persisted)
                scheduleJobsRefresh()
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
    }, [retryJobs])

    useEffect(() => {
        if (IS_STATIC_PARQUET) return
        const isAndroidWebView = /Android/i.test(navigator.userAgent)
        if (!isAndroidWebView) return
        const handleVisibilityChange = () => {
            if (document.visibilityState === 'hidden') {
                void pauseOpenatsForBackground().catch(() => undefined)
                return
            }
            if (document.visibilityState === 'visible') {
                void resumeOpenatsFromBackground()
                    .then((resumed) => {
                        if (resumed) retryJobs()
                    })
                    .catch(() => undefined)
            }
        }
        document.addEventListener('visibilitychange', handleVisibilityChange)
        return () => document.removeEventListener('visibilitychange', handleVisibilityChange)
    }, [retryJobs])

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
