import { invoke } from '@tauri-apps/api/core'
import type {
    JobMarker,
    OpenatsDiscoverSummary,
    OpenatsDumpSummary,
    OpenatsPipelineSummary,
    OpenatsStatus,
    OpenatsValidationSummary,
    OpenatsVerifySummary,
    WatchlistCategory,
} from '@/types'

export async function loadJobs(): Promise<JobMarker[]> {
    return invoke<JobMarker[]>('load_jobs')
}

export async function loadWatchlists(): Promise<WatchlistCategory[]> {
    return invoke<WatchlistCategory[]>('load_watchlists')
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

export async function cancelOpenatsCollection(): Promise<boolean> {
    return invoke<boolean>('openats_cancel')
}

export async function discoverCompanies(ats: string | null = null, dryRun = false): Promise<OpenatsDiscoverSummary> {
    return invoke<OpenatsDiscoverSummary>('openats_discover', { ats, dryRun })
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

export async function loadOpenatsDatabase(): Promise<{ companies: number; watchlists: number }> {
    return invoke<{ companies: number; watchlists: number }>('openats_load_database')
}

export async function getOpenatsWatchlistTitles(): Promise<string[]> {
    return invoke<string[]>('openats_watchlist_titles')
}
