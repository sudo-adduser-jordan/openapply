import type { ReactNode } from 'react'
import { useData, type Resource } from '@/data/DataProvider'
import { IS_STATIC_PARQUET } from '@/lib/data-source'
import type { JobMarker } from '@/types'
import { PageHeader } from './PageHeader'
import { Footer } from './Footer'
import { StartCollectionPage } from './StartCollectionPage'

export function DataState({ loading, error, onRetry }: { loading: boolean; error: string | null; onRetry: () => void }) {
    return (
        <div className='viewport-scroll flex min-h-dvh flex-col overflow-y-auto bg-[var(--bg)] text-[var(--ink)]'>
            <PageHeader />
            <main className='flex flex-1 items-center justify-center px-6 py-16 max-sm:px-4'>
                {loading ? (
                    <div role='status' className='flex flex-col items-center gap-3 text-center'>
                        <span
                            aria-hidden='true'
                            className='size-6 animate-spin rounded-full border-2 border-[var(--line-strong)] border-t-[var(--brand)]'
                        />
                        <p className='text-sm text-[var(--ink-mute)]'>Loading data…</p>
                    </div>
                ) : (
                    <div role='alert' className='w-full max-w-md text-center'>
                        <h1 className='text-xl font-semibold text-[var(--ink)]'>Couldn&apos;t load data</h1>
                        <p className='mt-2 text-sm text-[var(--ink-mute)]'>
                            {error ?? 'The data service did not respond. Check your connection and try again.'}
                        </p>
                        <button
                            type='button'
                            onClick={onRetry}
                            className='mt-5 inline-flex items-center justify-center rounded-md bg-[var(--ink)] px-4 py-2 text-[13px] font-medium text-[var(--bg)] transition-opacity hover:opacity-90'
                        >
                            Try again
                        </button>
                    </div>
                )}
            </main>
            <Footer />
        </div>
    )
}

function Gate<T>({ resource, children }: { resource: Resource<T>; children: (data: T) => ReactNode }) {
    if (resource.data === null) {
        return <DataState loading={resource.loading} error={resource.error} onRetry={resource.retry} />
    }
    return children(resource.data)
}

function needsCollection(jobs: JobMarker[]): boolean {
    return !IS_STATIC_PARQUET && jobs.length === 0
}

export function JobsGate({ children }: { children: (jobs: import('@/types').JobMarker[]) => ReactNode }) {
    const { jobs } = useData()
    return (
        <Gate resource={jobs}>
            {(data) => (needsCollection(data) ? <StartCollectionPage /> : children(data))}
        </Gate>
    )
}

export function JobsAndWatchlistsGate({
    children,
}: {
    children: (jobs: import('@/types').JobMarker[], watchlists: import('@/types').WatchlistCategory[]) => ReactNode
}) {
    const { jobs, watchlists } = useData()
    if (jobs.data === null) {
        return <DataState loading={jobs.loading} error={jobs.error} onRetry={jobs.retry} />
    }
    if (watchlists.data === null) {
        return <DataState loading={watchlists.loading} error={watchlists.error} onRetry={watchlists.retry} />
    }
    if (needsCollection(jobs.data)) {
        return <StartCollectionPage />
    }
    return children(jobs.data, watchlists.data)
}

export function ManifestGate({
    children,
}: {
    children: (
        jobs: import('@/types').JobMarker[],
        watchlists: import('@/types').WatchlistCategory[],
        companies: import('@/types').SqliteTableRow[],
        ats: import('@/types').SqliteTableRow[],
    ) => ReactNode
}) {
    const { jobs, watchlists, companies, ats } = useData()
    for (const resource of [watchlists, companies, ats]) {
        if (resource.data === null) {
            return <DataState loading={resource.loading} error={resource.error} onRetry={resource.retry} />
        }
    }
    if (jobs.data === null && jobs.loading) {
        return <DataState loading error={null} onRetry={jobs.retry} />
    }
    return children(jobs.data ?? [], watchlists.data!, companies.data!, ats.data!)
}
