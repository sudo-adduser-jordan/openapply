import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'
import { loadAts, loadCompanies, loadJobs, loadWatchlists } from '@/lib/backend'
import type { JobMarker, SqliteTableRow, WatchlistCategory } from '@/types'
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

export function DataProvider({ children }: { children: ReactNode }) {
    const jobsLoader = useCallback(async () => selectRecentJobs(await loadJobs()), [])
    const watchlistsLoader = useCallback(() => loadWatchlists(), [])
    const companiesLoader = useCallback(() => loadCompanies(), [])
    const atsLoader = useCallback(() => loadAts(), [])
    const jobs = useResource(jobsLoader)
    const watchlists = useResource(watchlistsLoader)
    const companies = useResource(companiesLoader)
    const ats = useResource(atsLoader)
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
