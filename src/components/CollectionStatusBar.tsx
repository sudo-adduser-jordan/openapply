import { useState } from 'react'
import { useOpenatsProgress } from '@/hooks/useOpenatsProgress'
import { pauseOpenatsCollection, resumeOpenatsCollection } from '@/lib/backend'

function errorMessage(error: unknown): string {
    if (typeof error === 'string') return error
    if (error instanceof Error) return error.message
    return 'Could not update collection.'
}

export function CollectionStatusBar() {
    const progress = useOpenatsProgress()
    const [controlBusy, setControlBusy] = useState(false)
    const [error, setError] = useState<string | null>(null)
    if (!progress || progress.done) return null

    const total = progress.total
    const processed = progress.processed
    const hasTotal = total > 0
    const percent = hasTotal ? Math.min(100, Math.max(0, Math.round((processed / total) * 100))) : 0
    const paused = Boolean(progress.paused)
    const determining = !paused && (!hasTotal || processed === 0)
    const barClass = paused
        ? 'h-full rounded-full bg-[var(--brand)] opacity-60'
        : determining
          ? 'h-full rounded-full bg-[var(--brand)] collection-progress-indeterminate'
          : 'h-full rounded-full bg-[var(--brand)] collection-progress-fill'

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

    return (
        <div
            className='-mx-6 -mb-3.5 mt-3 border-t-2 border-dotted border-[color:var(--line-strong)] px-6 py-2'
            aria-label='Collection status'
        >
            <div className='flex flex-wrap items-center justify-between gap-x-4 gap-y-1 text-[11px] text-[var(--ink-mute)]'>
                <span className='inline-flex items-center gap-2 font-medium text-[var(--ink-soft)]'>
                    {paused ? 'Collection paused' : 'Collecting jobs…'}
                    <button
                        type='button'
                        disabled={controlBusy}
                        onClick={togglePause}
                        aria-label={paused ? 'Resume collection' : 'Pause collection'}
                        className='rounded border border-[var(--line-strong)] px-2 py-0.5 text-[10px] font-medium text-[var(--ink-soft)] disabled:opacity-50'
                    >
                        {paused ? 'Resume' : 'Pause'}
                    </button>
                </span>
                <span className='tabular-nums'>
                    {(processed ?? 0).toLocaleString()} / {(total ?? 0).toLocaleString()} companies ·{' '}
                    {(progress.jobs_collected ?? 0).toLocaleString()} fetched ·{' '}
                    {(progress.jobs_persisted ?? 0).toLocaleString()} saved ·{' '}
                    {(progress.failures ?? 0).toLocaleString()} failures
                </span>
            </div>
            {error && (
                <p role='alert' className='mt-1 text-[10px] text-[var(--ink-mute)]'>
                    {error}
                </p>
            )}
            <div
                role='progressbar'
                aria-label='Collection status'
                aria-valuemin={0}
                aria-valuemax={hasTotal ? total : undefined}
                aria-valuenow={hasTotal ? processed : undefined}
                aria-valuetext={hasTotal ? `${percent}%${paused ? ' paused' : ''}` : paused ? 'Paused' : 'Collecting'}
                className='mt-1.5 h-1 w-full overflow-hidden rounded-full bg-[var(--paper-3)]'
            >
                <div
                    className={barClass}
                    style={determining ? undefined : { width: `${percent}%` }}
                />
            </div>
        </div>
    )
}
