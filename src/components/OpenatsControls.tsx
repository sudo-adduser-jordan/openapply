import { useCallback, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import {
    cancelOpenatsCollection,
    collectAll,
    collectCompany,
    discoverCompanies,
    dumpOpenats,
    getOpenatsStatus,
    loadOpenatsDatabase,
    validateJobs,
    verifyDiscoverySources,
} from '@/lib/backend'
import type { OpenatsPipelineSummary, OpenatsProgress, OpenatsStatus } from '@/types'

function errorMessage(error: unknown): string {
    if (typeof error === 'string') return error
    if (error instanceof Error) return error.message
    return 'Unknown error'
}

export function OpenatsControls() {
    const [status, setStatus] = useState<OpenatsStatus | null>(null)
    const [progress, setProgress] = useState<OpenatsProgress | null>(null)
    const [summary, setSummary] = useState<OpenatsPipelineSummary | null>(null)
    const [company, setCompany] = useState('')
    const [message, setMessage] = useState<string | null>(null)
    const [busy, setBusy] = useState(false)

    const refresh = useCallback(async () => {
        try {
            setStatus(await getOpenatsStatus())
        } catch (error) {
            setMessage(errorMessage(error))
        }
    }, [])

    useEffect(() => {
        void refresh()
        let unlisten: (() => void) | undefined
        listen<OpenatsProgress>('openats-progress', (event) => {
            setProgress(event.payload)
        })
            .then((fn) => {
                unlisten = fn
            })
            .catch(() => undefined)
        return () => unlisten?.()
    }, [refresh])

    async function runAction(action: () => Promise<unknown>, label: string) {
        setBusy(true)
        setMessage(null)
        try {
            const result = await action()
            if (result && typeof result === 'object' && 'total_companies' in result) {
                setSummary(result as OpenatsPipelineSummary)
            } else {
                setMessage(`${label} complete`)
            }
            await refresh()
        } catch (error) {
            setMessage(errorMessage(error))
        } finally {
            setBusy(false)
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
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => runAction(cancelOpenatsCollection, 'Cancel')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Cancel
                </button>
            </div>

            <div className='flex flex-wrap items-center gap-2'>
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => runAction(() => collectAll({ concurrent: false, includeDescriptions: true }), 'Collect all')}
                    className='rounded-md bg-[var(--ink)] px-3 py-1.5 text-xs font-semibold text-[var(--bg)] disabled:opacity-50'
                >
                    Collect all
                </button>
                <input
                    value={company}
                    onChange={(event) => setCompany(event.target.value)}
                    placeholder='company slug or name'
                    className='rounded-md border border-[var(--line-strong)] bg-transparent px-2.5 py-1.5 text-xs'
                />
                <button
                    type='button'
                    disabled={busy || !company.trim()}
                    onClick={() => runAction(() => collectCompany([company.trim()], { concurrent: false }), 'Collect company')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Collect company
                </button>
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => runAction(() => discoverCompanies(null, true), 'Discover')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Discover
                </button>
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => runAction(() => verifyDiscoverySources(true, false), 'Verify')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Verify sources
                </button>
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => runAction(() => validateJobs(16, true), 'Validate jobs')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Validate jobs
                </button>
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => runAction(() => dumpOpenats('recent'), 'Dump recent')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Dump recent
                </button>
                <button
                    type='button'
                    disabled={busy}
                    onClick={() => runAction(loadOpenatsDatabase, 'Load seed data')}
                    className='rounded-md border border-[var(--line-strong)] px-3 py-1.5 text-xs font-medium disabled:opacity-50'
                >
                    Load seed data
                </button>
            </div>

            {progress && (
                <p className='mt-3 text-xs text-[var(--ink-soft)]'>
                    {progress.processed}/{progress.total} companies · {progress.jobs_collected} jobs collected · {progress.failures}{' '}
                    failures
                    {progress.slug ? ` · ${progress.ats ?? ''} ${progress.slug}` : ''}
                </p>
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
