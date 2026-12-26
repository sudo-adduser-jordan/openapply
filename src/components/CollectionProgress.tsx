import type { OpenatsProgress } from '@/types'

interface CollectionProgressProps {
    progress: OpenatsProgress | null
    active?: boolean
    className?: string
}

function count(value: number | undefined): string {
    return (value ?? 0).toLocaleString()
}

export function CollectionProgress({ progress, active = true, className = '' }: CollectionProgressProps) {
    const total = progress?.total ?? 0
    const processed = progress?.processed ?? 0
    const collected = progress?.jobs_collected ?? 0
    const persisted = progress?.jobs_persisted ?? 0
    const failures = progress?.failures ?? 0
    const hasTotal = total > 0
    const percent = hasTotal ? Math.min(100, Math.max(0, Math.round((processed / total) * 100))) : 0
    const paused = Boolean(progress?.paused) && !progress?.done
    const running = active && !paused
    const determining = running && (!hasTotal || (processed === 0 && !progress?.done))
    const current = progress?.slug ? [progress.ats, progress.slug].filter(Boolean).join(' · ') : null
    const label = progress?.done ? 'Collection finished' : paused ? 'Collection paused' : running ? 'Collecting jobs…' : 'Collection paused'
    const barClass = paused
        ? 'h-full rounded-full bg-[var(--brand)] opacity-60'
        : determining
          ? 'h-full rounded-full bg-[var(--brand)] collection-progress-indeterminate'
          : running
            ? 'h-full rounded-full bg-[var(--brand)] collection-progress-fill'
            : 'h-full rounded-full bg-[var(--brand)]'

    return (
        <div
            className={`rounded-lg border border-[var(--line)] bg-[var(--paper-2)] p-4 ${className}`}
            role='group'
            aria-label='Collection progress'
        >
            <div className='flex flex-wrap items-center justify-between gap-2'>
                <span className='text-sm font-medium text-[var(--ink)]'>{label}</span>
                {hasTotal && (
                    <span className='text-xs tabular-nums text-[var(--ink-mute)]'>
                        {count(processed)} / {count(total)} companies · {percent}%
                    </span>
                )}
            </div>
            <div
                role='progressbar'
                aria-label='Collection progress'
                aria-valuemin={0}
                aria-valuemax={hasTotal ? total : undefined}
                aria-valuenow={hasTotal ? processed : undefined}
                aria-valuetext={hasTotal ? `${percent}%${paused ? ' paused' : ''}` : paused ? 'Paused' : 'Collecting'}
                className='mt-3 h-2 w-full overflow-hidden rounded-full bg-[var(--paper-3)]'
            >
                <div
                    className={barClass}
                    style={determining ? undefined : { width: `${percent}%` }}
                />
            </div>
            <dl className='mt-3 grid grid-cols-2 gap-x-4 gap-y-2 text-xs sm:grid-cols-4'>
                <div>
                    <dt className='text-[var(--ink-mute)]'>Companies</dt>
                    <dd className='font-medium tabular-nums text-[var(--ink)]'>
                        {count(processed)} / {count(total)}
                    </dd>
                </div>
                <div>
                    <dt className='text-[var(--ink-mute)]'>Jobs fetched</dt>
                    <dd className='font-medium tabular-nums text-[var(--ink)]'>{count(collected)}</dd>
                </div>
                <div>
                    <dt className='text-[var(--ink-mute)]'>Jobs saved</dt>
                    <dd className='font-medium tabular-nums text-[var(--ink)]'>{count(persisted)}</dd>
                </div>
                <div>
                    <dt className='text-[var(--ink-mute)]'>Failures</dt>
                    <dd className='font-medium tabular-nums text-[var(--ink)]'>{count(failures)}</dd>
                </div>
            </dl>
            {current && (
                <p className='mt-2 truncate text-xs text-[var(--ink-soft)]'>
                    Current: <span className='font-medium text-[var(--ink)]'>{current}</span>
                </p>
            )}
            {progress?.error && (
                <p className='mt-2 text-xs text-[var(--ink-soft)]'>Last error: {progress.error}</p>
            )}
        </div>
    )
}
