import { invoke } from '@tauri-apps/api/core'
import type {
    JobMarker,
    OpenatsDumpSummary,
    OpenatsPipelineSummary,
    OpenatsProgress,
    OpenatsCollectionsSnapshot,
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

export async function collectAll(
    options: { skip?: string[]; includeDescriptions?: boolean } = {},
): Promise<OpenatsPipelineSummary> {
    return invoke<OpenatsPipelineSummary>('openats_collect_all', options)
}

export async function getOpenatsProgress(): Promise<OpenatsProgress | null> {
    return invoke<OpenatsProgress | null>('openats_progress')
}

export async function pauseOpenatsCollection(jobId?: number): Promise<boolean> {
    return invoke<boolean>('openats_pause', { jobId: jobId ?? null })
}

export async function resumeOpenatsCollection(jobId?: number): Promise<boolean> {
    return invoke<boolean>('openats_resume', { jobId: jobId ?? null })
}

export async function startOpenatsCollection(
    kind: 'all' | 'company' | 'ats' | 'watchlist',
    targets: string[] = [],
    options: { skip?: string[]; includeDescriptions?: boolean } = {},
): Promise<OpenatsCollectionsSnapshot> {
    return invoke<OpenatsCollectionsSnapshot>('openats_start_collection', {
        kind,
        targets,
        ...options,
    })
}

export async function getOpenatsCollections(): Promise<OpenatsCollectionsSnapshot> {
    return invoke<OpenatsCollectionsSnapshot>('openats_collections')
}

export async function pauseOpenatsForBackground(): Promise<number[]> {
    return invoke<number[]>('openats_pause_for_background')
}

export async function resumeOpenatsFromBackground(): Promise<boolean> {
    return invoke<boolean>('openats_resume_from_background')
}

export async function cancelOpenatsCollection(jobId?: number): Promise<boolean> {
    return invoke<boolean>('openats_cancel', { jobId: jobId ?? null })
}

export async function verifyDiscoverySources(offline = false, verbose = false): Promise<OpenatsVerifySummary> {
    return invoke<OpenatsVerifySummary>('openats_discover_verify', { offline, verbose })
}

export async function validateJobs(workers = 16, dryRun = false): Promise<OpenatsValidationSummary> {
    return invoke<OpenatsValidationSummary>('openats_validate_jobs', { workers, dryRun })
}

export async function dropJobs(): Promise<number> {
    return invoke<number>('openats_drop_jobs')
}

export async function dumpOpenats(kind: string, args: string[] = []): Promise<OpenatsDumpSummary> {
    return invoke<OpenatsDumpSummary>('openats_dump', { kind, args })
}
