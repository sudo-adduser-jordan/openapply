'use client'

import { useState, useMemo } from 'react'
import { useApplied } from '@/hooks/use-applied'
import { AppliedJobButton } from '@/components/AppliedJobButton'
import { UnavailableJobCard } from '@/components/UnavailableJobCard'
import { formatAppliedDate, formatAppliedInputDate, toIsoFromDateInput } from '@/utils/format'
import { useDebounce } from '@/hooks/use-debounce'
import { filterJobsBySearch, sortJobsByLocation, sortJobsByCompany, sortJobsByRecent, sortJobsByTitle } from '@/utils/job-list-utils'
import type { JobMarker } from '@/types'
import { JobListSkeleton } from './JobListSkeleton'
import { JobListSearchSort } from './JobListSearchSort'
import { EmptyStateNoItems } from './EmptyStateNoItems'
import { EmptyStateNoResults } from './EmptyStateNoResults'
import { JobListItem } from './JobListItem'
import { ClearAllConfirm } from './ClearAllConfirm'
import { Checkmark } from './icons'

type SortOption = 'applied' | 'title' | 'company' | 'location' | 'recent'

interface AppliedJobsListProps {
    jobs: JobMarker[]
}

export function AppliedJobsList({ jobs }: AppliedJobsListProps) {
    const { appliedIds, applied, unmarkApplied, updateAppliedDate, clearAll, isLoading } = useApplied()
    const [searchText, setSearchText] = useState('')
    const debouncedSearchText = useDebounce(searchText, 300)
    const [sortBy, setSortBy] = useState<SortOption>('applied')
    const [editingJobId, setEditingJobId] = useState<string | null>(null)
    const [editDateValue, setEditDateValue] = useState<string>('')

    const appliedJobsMap = useMemo(() => new Map(applied.map((job) => [job.ats_id, job])), [applied])

    const availableAppliedJobs = useMemo(() => jobs.filter((job) => appliedIds.includes(job.ats_id)), [jobs, appliedIds])

    const unavailableJobs = useMemo(
        () => applied.filter((appliedJob) => !jobs.find((job) => job.ats_id === appliedJob.ats_id)),
        [applied, jobs],
    )

    const processedJobs = useMemo(() => {
        const filtered = filterJobsBySearch(availableAppliedJobs, debouncedSearchText)

        const sorted = [...filtered]
        switch (sortBy) {
            case 'location':
                sortJobsByLocation(sorted)
                break
            case 'company':
                sortJobsByCompany(sorted)
                break
            case 'recent':
                sortJobsByRecent(sorted)
                break
            case 'applied':
                sorted.sort((a, b) => {
                    const appliedA = appliedJobsMap.get(a.ats_id)?.applied_at
                    const appliedB = appliedJobsMap.get(b.ats_id)?.applied_at
                    const timeA = appliedA ? Date.parse(appliedA) : Number.NEGATIVE_INFINITY
                    const timeB = appliedB ? Date.parse(appliedB) : Number.NEGATIVE_INFINITY
                    return timeB - timeA
                })
                break
            case 'title':
            default:
                sortJobsByTitle(sorted)
                break
        }

        return sorted
    }, [availableAppliedJobs, debouncedSearchText, sortBy, appliedJobsMap])

    const totalAppliedCount = appliedIds.length
    const hasAnyAppliedJobs = totalAppliedCount > 0

    if (isLoading) return <JobListSkeleton />

    return (
        <div className='space-y-3'>
            {hasAnyAppliedJobs && (
                <div className='flex items-center justify-between'>
                    <div className='text-[13px] text-[var(--ink-mute)]'>
                        {totalAppliedCount} applied job{totalAppliedCount === 1 ? '' : 's'}
                    </div>
                    <ClearAllConfirm message='Clear all applied jobs?' onClear={clearAll} />
                </div>
            )}

            {hasAnyAppliedJobs && (
                <JobListSearchSort
                    searchText={searchText}
                    onSearchChange={setSearchText}
                    sortBy={sortBy}
                    onSortChange={(v) => setSortBy(v as SortOption)}
                    sortOptions={[
                        { value: 'applied', label: 'Applied' },
                        { value: 'recent', label: 'Recent' },
                        { value: 'title', label: 'Title' },
                        { value: 'company', label: 'Company' },
                        { value: 'location', label: 'Location' },
                    ]}
                    placeholder='Search applied jobs...'
                    searchLabel='Search applied jobs'
                    resultCount={processedJobs.length}
                    searchResultLabel='applied jobs'
                />
            )}

            <div className='min-h-[400px]'>
                {!hasAnyAppliedJobs ? (
                    <EmptyStateNoItems
                        icon={<Checkmark width={32} height={32} className='text-[var(--ink-mute)]' />}
                        title='No applied jobs yet'
                        description='Mark jobs as applied to track your progress here'
                    />
                ) : processedJobs.length === 0 && !unavailableJobs.length ? (
                    <EmptyStateNoResults />
                ) : (
                    <>
                        {processedJobs.length > 0 && (
                            <div className='divide-y divide-[var(--line)]'>
                                {processedJobs.map((job, index) => {
                                    const appliedAt = appliedJobsMap.get(job.ats_id)?.applied_at
                                    const appliedDate = formatAppliedDate(appliedAt)
                                    const isEditing = editingJobId === job.ats_id

                                    return (
                                        <JobListItem
                                            key={job.ats_id || `${job.company}-${job.title}-${index}`}
                                            job={job}
                                            index={index}
                                            actions={
                                                <>
                                                    {appliedDate && !isEditing && (
                                                        <span className='text-[10px] md:text-[11px] font-medium rounded-md px-[6px] py-0.5 border bg-[var(--paper-3)] text-[var(--ink-soft)] border-[var(--line)]'>
                                                            Applied {appliedDate}
                                                        </span>
                                                    )}
                                                    <AppliedJobButton
                                                        atsId={job.ats_id}
                                                        name={job.title}
                                                        company={job.company}
                                                        variant='icon'
                                                    />
                                                </>
                                            }
                                            bottomActions={
                                                !isEditing ? (
                                                    <>
                                                        <button
                                                            onClick={() => {
                                                                setEditingJobId(job.ats_id)
                                                                setEditDateValue(formatAppliedInputDate(appliedAt))
                                                            }}
                                                            className='inline-flex min-h-6 items-center gap-1 rounded-md border border-[var(--line)] bg-[var(--paper-3)] px-[10px] py-0.5 text-[11px] font-medium text-[var(--ink)] transition-[border-color,background-color] duration-200 ease-in-out hover:border-[var(--line-strong)] hover:bg-[var(--paper-2)] md:text-[12px]'
                                                        >
                                                            Edit date
                                                        </button>
                                                        <button
                                                            onClick={() => unmarkApplied(job.ats_id)}
                                                            className='inline-flex min-h-6 items-center gap-1 rounded-md border border-[var(--line)] bg-[var(--paper-3)] px-[10px] py-0.5 text-[11px] font-medium text-[var(--ink)] transition-[border-color,background-color] duration-200 ease-in-out hover:border-red-500/30 hover:bg-red-500/20 hover:text-red-400 md:text-[12px]'
                                                        >
                                                            Remove
                                                        </button>
                                                    </>
                                                ) : (
                                                    <div className='flex items-center gap-2'>
                                                        <input
                                                            type='date'
                                                            aria-label='Applied date'
                                                            value={editDateValue}
                                                            onChange={(e) => setEditDateValue(e.target.value)}
                                                            className='min-h-6 rounded-md border border-[var(--line)] bg-[var(--paper-3)] px-2 py-0.5 text-[11px] text-[var(--ink)] md:text-[12px]'
                                                        />
                                                        <button
                                                            onClick={() => {
                                                                updateAppliedDate(job.ats_id, toIsoFromDateInput(editDateValue))
                                                                setEditingJobId(null)
                                                            }}
                                                            className='inline-flex min-h-6 items-center gap-1 rounded-md border border-[var(--line)] bg-[var(--paper-3)] px-[10px] py-0.5 text-[11px] font-medium text-[var(--ink)] transition-[border-color,background-color] duration-200 ease-in-out hover:border-[var(--line-strong)] hover:bg-[var(--paper-2)] md:text-[12px]'
                                                        >
                                                            Save
                                                        </button>
                                                        <button
                                                            onClick={() => {
                                                                setEditingJobId(null)
                                                                setEditDateValue('')
                                                            }}
                                                            className='inline-flex min-h-6 items-center gap-1 rounded-md border border-[var(--line)] bg-[var(--paper-3)] px-[10px] py-0.5 text-[11px] font-medium text-[var(--ink)] transition-[border-color,background-color] duration-200 ease-in-out hover:border-[var(--line-strong)] hover:bg-[var(--paper-2)] md:text-[12px]'
                                                        >
                                                            Cancel
                                                        </button>
                                                    </div>
                                                )
                                            }
                                        />
                                    )
                                })}
                            </div>
                        )}

                        {unavailableJobs.length > 0 && (
                            <div className='mt-8 pt-8 border-t border-[var(--line)]'>
                                <h3 className='text-[14px] font-medium text-[var(--ink-soft)] mb-3'>
                                    No Longer Available ({unavailableJobs.length})
                                </h3>
                                <div className='divide-y divide-[var(--line)]'>
                                    {unavailableJobs.map((appliedJob) => (
                                        <UnavailableJobCard
                                            key={appliedJob.ats_id}
                                            atsId={appliedJob.ats_id}
                                            name={appliedJob.name}
                                            company={appliedJob.company}
                                            onRemove={unmarkApplied}
                                        />
                                    ))}
                                </div>
                            </div>
                        )}
                    </>
                )}
            </div>
        </div>
    )
}
