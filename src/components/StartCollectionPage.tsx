import { useState } from 'react'
import {
    cancelOpenatsCollection,
    collectAll,
    pauseOpenatsCollection,
    resumeOpenatsCollection,
} from '@/lib/backend'
import { useData } from '@/data/DataProvider'
import { useOpenatsProgress } from '@/hooks/useOpenatsProgress'
import { PageHeader } from './PageHeader'
import { Footer } from './Footer'
import { CollectionProgress } from './CollectionProgress'

function errorMessage(error: unknown): string {
    if (typeof error === 'string') return error
    if (error instanceof Error) return error.message
    return 'Could not start data collection.'
}

export function StartCollectionPage() {
    const { jobs, watchlists, companies, ats } = useData()
    const progress = useOpenatsProgress()
    const [busy, setBusy] = useState(false)
    const [controlBusy, setControlBusy] = useState(false)
    const [error, setError] = useState<string | null>(null)

    const active = busy || Boolean(progress && !progress.done)
    const paused = Boolean(progress?.paused) && !progress?.done

    async function startCollection() {
        setBusy(true)
        setError(null)
        try {
            await collectAll({ concurrent: false, includeDescriptions: true })
            jobs.retry()
            watchlists.retry()
            companies.retry()
            ats.retry()
        } catch (err) {
            setError(errorMessage(err))
        } finally {
            setBusy(false)
        }
    }

    async function togglePause() {
        setControlBusy(true)
        setError(null)
        try {
            const changed = paused ? await resumeOpenatsCollection() : await pauseOpenatsCollection()
            if (!changed) setError('No collection is running.')
        } catch (err) {
            setError(errorMessage(err))
        } finally {
            setControlBusy(false)
        }
    }

    async function cancelCollection() {
        setControlBusy(true)
        setError(null)
        try {
            const cancelled = await cancelOpenatsCollection()
            if (!cancelled) setError('No collection is running.')
        } catch (err) {
            setError(errorMessage(err))
        } finally {
            setControlBusy(false)
        }
    }

    return (
        <div className='viewport-scroll flex min-h-dvh flex-col overflow-y-auto bg-[var(--bg)] text-[var(--ink)]'>
            <PageHeader showCollectionProgress={false} />
            <main className='flex flex-1 items-center justify-center px-6 py-16 max-sm:px-4'>
                <div className='w-full max-w-md text-center'>
                    <h1 className='text-xl font-semibold text-[var(--ink)]'>No jobs yet</h1>
                    <p className='mt-2 text-sm text-[var(--ink-mute)]'>
                        This database has no jobs yet. Start data collection to fetch jobs from your local companies.
                    </p>
                    {error && (
                        <p role='alert' className='mt-3 text-sm text-[var(--ink-mute)]'>
                            {error}
                        </p>
                    )}
                    <button
                        type='button'
                        disabled={active}
                        onClick={startCollection}
                        className='mt-5 inline-flex items-center justify-center rounded-md bg-[var(--ink)] px-4 py-2 text-[13px] font-medium text-[var(--bg)] transition-opacity hover:opacity-90 disabled:opacity-50'
                    >
                        {active ? (paused ? 'Collection paused' : 'Collecting data…') : 'Start data collection'}
                    </button>
                    {active && (
                        <div className='mt-3 flex items-center justify-center gap-2'>
                            <button
                                type='button'
                                disabled={controlBusy}
                                onClick={togglePause}
                                aria-label={paused ? 'Resume collection' : 'Pause collection'}
                                className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                            >
                                {paused ? 'Resume' : 'Pause'}
                            </button>
                            <button
                                type='button'
                                disabled={controlBusy}
                                onClick={cancelCollection}
                                className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                            >
                                Cancel
                            </button>
                        </div>
                    )}
                    {active && (
                        <div className='mt-6 text-left'>
                            <CollectionProgress progress={progress} active={active} />
                        </div>
                    )}
                </div>
            </main>
            <Footer />
        </div>
    )
}
