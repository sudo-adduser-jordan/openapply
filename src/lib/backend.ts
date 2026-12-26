import { invoke } from '@tauri-apps/api/core'
import type { JobMarker, WatchlistCategory } from '@/types'

export async function loadJobs(): Promise<JobMarker[]> {
    return invoke<JobMarker[]>('load_jobs')
}

export async function loadWatchlists(): Promise<WatchlistCategory[]> {
    return invoke<WatchlistCategory[]>('load_watchlists')
}
