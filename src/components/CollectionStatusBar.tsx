import { useOpenatsProgress } from '@/hooks/useOpenatsProgress'

export function CollectionStatusBar() {
    const progress = useOpenatsProgress()
    if (!progress || progress.done) return null

    const total = progress.total
    const processed = progress.processed
    const hasTotal = total > 0
    const percent = hasTotal ? Math.min(100, Math.max(0, Math.round((processed / total) * 100))) : 0
    const determining = !hasTotal || processed === 0

    return (
        <div
            className='-mx-6 -mb-3.5 mt-3 border-t border-dotted border-[var(--line)] px-6 py-2'
            aria-label='Collection status'
        >
            <div className='flex flex-wrap items-center justify-between gap-x-4 gap-y-1 text-[11px] text-[var(--ink-mute)]'>
                <span className='font-medium text-[var(--ink-soft)]'>Collecting jobs…</span>
                <span className='tabular-nums'>
                    {(processed ?? 0).toLocaleString()} / {(total ?? 0).toLocaleString()} companies ·{' '}
                    {(progress.jobs_collected ?? 0).toLocaleString()} fetched ·{' '}
                    {(progress.jobs_persisted ?? 0).toLocaleString()} saved ·{' '}
                    {(progress.failures ?? 0).toLocaleString()} failures
                </span>
            </div>
            <div
                role='progressbar'
                aria-label='Collection status'
                aria-valuemin={0}
                aria-valuemax={hasTotal ? total : undefined}
                aria-valuenow={hasTotal ? processed : undefined}
                aria-valuetext={hasTotal ? `${percent}%` : 'Collecting'}
                className='mt-1.5 h-1 w-full overflow-hidden rounded-full bg-[var(--paper-3)]'
            >
                <div
                    className={`h-full rounded-full bg-[var(--brand)] ${
                        determining ? 'collection-progress-indeterminate' : 'collection-progress-fill'
                    }`}
                    style={determining ? undefined : { width: `${percent}%` }}
                />
            </div>
        </div>
    )
}
