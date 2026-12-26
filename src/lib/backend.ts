import { invoke } from '@tauri-apps/api/core'
import type {
    JobMarker,
    OpenatsDumpSummary,
    OpenatsPipelineSummary,
    OpenatsProgress,
    OpenatsQueueSnapshot,
    OpenatsStatus,
    OpenatsValidationSummary,
    OpenatsVerifySummary,
    SqliteTableRow,
    WatchlistCategory,
} from '@/types'

export async function loadJobs(): Promise<JobMarker[]> {
    if (import.meta.env.VITE_DATA_SOURCE === 'parquet') {
        const { loadParquetJobs } = await import('@/lib/parquet-web')
        return loadParquetJobs()
    }
    return invoke<JobMarker[]>('load_jobs')
}

export async function loadWatchlists(): Promise<WatchlistCategory[]> {
    if (import.meta.env.VITE_DATA_SOURCE === 'parquet') {
        const { loadParquetWatchlists } = await import('@/lib/parquet-web')
        return loadParquetWatchlists()
    }
    return invoke<WatchlistCategory[]>('load_watchlists')
}

export async function loadCompanies(): Promise<SqliteTableRow[]> {
    if (import.meta.env.VITE_DATA_SOURCE === 'parquet') {
        const { loadParquetCompanies } = await import('@/lib/parquet-web')
        return loadParquetCompanies()
    }
    return invoke<SqliteTableRow[]>('load_companies')
}

export async function loadAts(): Promise<SqliteTableRow[]> {
    if (import.meta.env.VITE_DATA_SOURCE === 'parquet') {
        const { loadParquetAts } = await import('@/lib/parquet-web')
        return loadParquetAts()
    }
    return invoke<SqliteTableRow[]>('load_ats')
}

export async function getOpenatsStatus(): Promise<OpenatsStatus> {
    return invoke<OpenatsStatus>('openats_status')
}

export async function collectAll(
    options: { skip?: string[]; concurrent?: boolean; includeDescriptions?: boolean } = {},
): Promise<OpenatsPipelineSummary> {
    return invoke<OpenatsPipelineSummary>('openats_collect_all', options)
}

export async function collectCompany(
    companies: string[],
    options: { concurrent?: boolean; includeDescriptions?: boolean } = {},
): Promise<OpenatsPipelineSummary> {
    return invoke<OpenatsPipelineSummary>('openats_collect_company', { companies, ...options })
}

export async function collectAts(
    ats: string[],
    options: { skip?: string[]; concurrent?: boolean; includeDescriptions?: boolean } = {},
): Promise<OpenatsPipelineSummary> {
    return invoke<OpenatsPipelineSummary>('openats_collect_ats', { ats, ...options })
}

export async function collectWatchlist(
    watchlist: string | null,
    options: { skipAts?: string[]; concurrent?: boolean; includeDescriptions?: boolean } = {},
): Promise<OpenatsPipelineSummary> {
    return invoke<OpenatsPipelineSummary>('openats_collect_watchlist', {
        watchlist,
        ...options,
    })
}

export async function getOpenatsProgress(): Promise<OpenatsProgress | null> {
    return invoke<OpenatsProgress | null>('openats_progress')
}

export async function pauseOpenatsCollection(): Promise<boolean> {
    return invoke<boolean>('openats_pause')
}

export async function resumeOpenatsCollection(): Promise<boolean> {
    return invoke<boolean>('openats_resume')
}

export async function enqueueCollection(
    kind: 'all' | 'company' | 'ats' | 'watchlist',
    targets: string[] = [],
    options: { skip?: string[]; concurrent?: boolean; includeDescriptions?: boolean } = {},
): Promise<OpenatsQueueSnapshot> {
    return invoke<OpenatsQueueSnapshot>('openats_enqueue_collection', {
        kind,
        targets,
        ...options,
    })
}

export async function getOpenatsQueue(): Promise<OpenatsQueueSnapshot> {
    return invoke<OpenatsQueueSnapshot>('openats_queue')
}

export async function removeQueuedCollection(id: number): Promise<OpenatsQueueSnapshot> {
    return invoke<OpenatsQueueSnapshot>('openats_remove_queued', { id })
}

export async function cancelOpenatsCollection(): Promise<boolean> {
    return invoke<boolean>('openats_cancel')
}

export async function verifyDiscoverySources(offline = false, verbose = false): Promise<OpenatsVerifySummary> {
    return invoke<OpenatsVerifySummary>('openats_discover_verify', { offline, verbose })
}

export async function validateJobs(workers = 16, dryRun = false): Promise<OpenatsValidationSummary> {
    return invoke<OpenatsValidationSummary>('openats_validate_jobs', { workers, dryRun })
}

export async function validateCompanies(workers = 16, dryRun = false): Promise<OpenatsValidationSummary> {
    return invoke<OpenatsValidationSummary>('openats_validate_companies', { workers, dryRun })
}

export async function dumpOpenats(kind: string, args: string[] = []): Promise<OpenatsDumpSummary> {
    return invoke<OpenatsDumpSummary>('openats_dump', { kind, args })
}

export async function loadOpenatsDatabase(): Promise<{ companies: number; watchlists: number; ats: number }> {
    return invoke<{ companies: number; watchlists: number; ats: number }>('openats_load_database')
}

export async function getOpenatsWatchlistTitles(): Promise<string[]> {
    return invoke<string[]>('openats_watchlist_titles')
}
