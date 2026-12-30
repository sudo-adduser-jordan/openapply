import { useState } from 'react'
import { useOpenatsCollections } from '@/hooks/useOpenatsCollections'
import { useOpenatsProgress } from '@/hooks/useOpenatsProgress'
import { cancelOpenatsCollection, pauseOpenatsCollection, resumeOpenatsCollection } from '@/lib/backend'
import type { OpenatsProgress } from '@/types'

interface StatusItem {
    key: string
    id?: number
    label: string
    paused: boolean
    progress: OpenatsProgress
}

function errorMessage(error: unknown): string {
    if (typeof error === 'string') return error
    if (error instanceof Error) return error.message
    return 'Could not update collection.'
}

export function CollectionStatusBar() {
    const { collections } = useOpenatsCollections()
    const progress = useOpenatsProgress()
    const [controlBusy, setControlBusy] = useState<Record<string, boolean>>({})
    const [errors, setErrors] = useState<Record<string, string>>({})

    const activeItems: StatusItem[] = (collections?.active ?? []).map((job) => ({
        key: String(job.id),
        id: job.id,
        label: job.label,
        paused: Boolean(job.paused || job.progress.paused),
        progress: job.progress,
    }))
    const items: StatusItem[] =
        activeItems.length > 0
            ? activeItems
            : progress && !progress.done
              ? [
                    {
                        key: 'current',
                        id: progress.job_id ?? undefined,
                        label: progress.slug
                            ? `Company: ${progress.slug}`
                            : progress.ats
                              ? `ATS: ${progress.ats}`
                              : 'Running collection',
                        paused: Boolean(progress.paused),
                        progress,
                    },
                ]
              : []

    if (items.length === 0) return null

    async function togglePause(item: StatusItem) {
        const key = item.key
        setControlBusy((previous) => ({ ...previous, [key]: true }))
        setErrors((previous) => {
            const next = { ...previous }
            delete next[key]
            return next
        })
        try {
            const changed = item.paused
                ? await resumeOpenatsCollection(item.id)
                : await pauseOpenatsCollection(item.id)
            if (!changed) {
                setErrors((previous) => ({ ...previous, [key]: 'No collection is running.' }))
            }
        } catch (error) {
            setErrors((previous) => ({ ...previous, [key]: errorMessage(error) }))
        } finally {
            setControlBusy((previous) => {
                const next = { ...previous }
                delete next[key]
                return next
            })
        }
    }

    async function cancelItem(item: StatusItem) {
        const key = item.key
        setControlBusy((previous) => ({ ...previous, [key]: true }))
        setErrors((previous) => {
            const next = { ...previous }
            delete next[key]
            return next
        })
        try {
            const cancelled = await cancelOpenatsCollection(item.id)
            if (!cancelled) {
                setErrors((previous) => ({ ...previous, [key]: 'No collection is running.' }))
            }
        } catch (error) {
            setErrors((previous) => ({ ...previous, [key]: errorMessage(error) }))
        } finally {
            setControlBusy((previous) => {
                const next = { ...previous }
                delete next[key]
                return next
            })
        }
    }

    return (
        <div
            className='-mx-6 -mb-3.5 mt-3 border-t-2 border-dotted border-[color:var(--line-strong)] px-6 py-2'
            aria-label='Collection status'
        >
            <div className='grid grid-cols-1 items-center gap-x-2 gap-y-1.5 text-[11px] text-[var(--ink-mute)] sm:grid-cols-[repeat(5,max-content)_minmax(0,1fr)]'>
                {items.map((item) => {
                    const current = item.progress
                    const total = current.total ?? 0
                    const processed = current.processed ?? 0
                    const hasTotal = total > 0
                    const percent = hasTotal
                        ? Math.min(100, Math.max(0, Math.round((processed / total) * 100)))
                        : 0
                    const paused = item.paused
                    const determining = !paused && (!hasTotal || processed === 0)
                    const barClass = paused
                        ? 'h-full rounded-full bg-[var(--brand)] opacity-60'
                        : determining
                          ? 'h-full rounded-full bg-[var(--brand)] collection-progress-indeterminate'
                          : 'h-full rounded-full bg-[var(--brand)] collection-progress-fill'
                    const busy = Boolean(controlBusy[item.key])
                    const error = errors[item.key]

                    return (
                        <div
                            key={item.key}
                            role='group'
                            aria-label={`Collection ${item.label}`}
                            className='col-span-full flex flex-col gap-2 sm:col-span-full sm:grid sm:grid-cols-subgrid sm:items-center sm:gap-x-2'
                        >
                            <div className='flex min-w-0 items-center gap-2 sm:contents'>
                                <span
                                    className='min-w-0 flex-1 truncate font-medium text-[var(--ink)] sm:max-w-[10rem] sm:flex-none'
                                    title={item.label}
                                >
                                    {item.label}
                                </span>
                                <span aria-hidden='true' className='hidden sm:inline'>
                                    ·
                                </span>
                                <div className='flex shrink-0 items-center gap-1.5'>
                                    <button
                                        type='button'
                                        disabled={busy}
                                        onClick={() => togglePause(item)}
                                        aria-label={`${paused ? 'Resume' : 'Pause'} ${item.label}`}
                                        className='shrink-0 whitespace-nowrap rounded border border-[var(--line-strong)] px-2 py-0.5 text-[10px] font-medium text-[var(--ink-soft)] disabled:opacity-50 sm:min-w-[3.25rem]'
                                    >
                                        {paused ? 'Resume' : 'Pause'}
                                    </button>
                                    {paused && (
                                        <button
                                            type='button'
                                            disabled={busy}
                                            onClick={() => cancelItem(item)}
                                            aria-label={`Cancel ${item.label}`}
                                            className='shrink-0 whitespace-nowrap rounded border border-[var(--line-strong)] px-2 py-0.5 text-[10px] font-medium text-[var(--ink-soft)] disabled:opacity-50 sm:min-w-[3.25rem]'
                                        >
                                            Cancel
                                        </button>
                                    )}
                                </div>
                            </div>
                            <div className='flex flex-wrap items-center justify-between gap-x-2 sm:contents'>
                                <span aria-hidden='true' className='hidden sm:inline'>
                                    ·
                                </span>
                                <span className='whitespace-nowrap font-medium text-[var(--ink-soft)]'>
                                    {paused ? 'Collection paused' : 'Collecting jobs…'}
                                </span>
                                <span className='text-right tabular-nums sm:justify-self-end'>
                                    {processed.toLocaleString()} / {total.toLocaleString()} companies ·{' '}
                                    {(current.jobs_persisted ?? 0).toLocaleString()} saved ·{' '}
                                    {(current.failures ?? 0).toLocaleString()} failures
                                </span>
                            </div>
                            {error && (
                                <p role='alert' className='col-span-full text-[10px] text-[var(--ink-mute)]'>
                                    {error}
                                </p>
                            )}
                            <div
                                role='progressbar'
                                aria-label={`Collection progress: ${item.label}`}
                                aria-valuemin={0}
                                aria-valuemax={hasTotal ? total : undefined}
                                aria-valuenow={hasTotal ? processed : undefined}
                                aria-valuetext={
                                    hasTotal
                                        ? `${percent}%${paused ? ' paused' : ''}`
                                        : paused
                                          ? 'Paused'
                                          : 'Collecting'
                                }
                                className='col-span-full mt-2 h-1 w-full overflow-hidden rounded-full bg-[var(--paper-3)]'
                            >
                                <div
                                    className={barClass}
                                    style={determining ? undefined : { width: `${percent}%` }}
                                />
                            </div>
                        </div>
                    )
                })}
            </div>
        </div>
    )
}
