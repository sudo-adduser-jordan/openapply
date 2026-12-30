'use client'

import { Link } from 'react-router'
import clsx from 'clsx'
import { formatExperience, formatSalary, formatJobDate, addUtmParams, getCountry } from '@/utils/format'
import type { JobMarker } from '@/types'
import { MapPinIcon } from './icons'
import { AppliedJobButton } from '@/components/AppliedJobButton'
import { SaveJobButton } from '@/components/SaveJobButton'

interface JobItemRowProps {
    job: JobMarker
    index: number
    currentPage: number
    pageSize: number
    hideCompanyName?: boolean
    now?: number
    showSalary?: boolean
}

export function JobItemRow({ job, index, currentPage, pageSize, hideCompanyName = false, now, showSalary = true }: JobItemRowProps) {
    const uniqueKey = `${job.ats_id || job.id || 'unknown'}-${(currentPage - 1) * pageSize + index}`
    const formattedDate = now ? formatJobDate(job, new Date(now)) : formatJobDate(job)
    const salary = formatSalary(job)
    const experience = formatExperience(job.experience)
    return (
        <div
            key={uniqueKey}
            className={clsx(
                'group flex items-center justify-between gap-3 border-b border-[var(--line)] px-3.5 py-2.5 transition-colors last:border-b-0 hover:bg-[color-mix(in_oklab,var(--fg)_3.5%,transparent)]',
                index % 2 === 1 && 'bg-[color-mix(in_oklab,var(--fg)_1.8%,transparent)]',
            )}
        >
            <div className='min-w-0 flex-1'>
                <div className='flex items-center gap-2'>
                    <a
                        href={addUtmParams(job.url)}
                        target='_blank'
                        rel='noopener noreferrer'
                        className='truncate text-[15px] font-medium leading-tight text-[var(--ink)] no-underline transition-colors group-hover:text-[var(--violet-deep)]'
                    >
                        {job.title}
                    </a>
                    {experience && <span className='shrink-0 text-[11px] text-[var(--ink-mute)]'>{experience}</span>}
                </div>
                <div className='mt-0.5 flex min-w-0 items-center gap-1.5 text-[12.5px] text-[var(--ink-mute)]'>
                    {!hideCompanyName && (
                        <span className='contents max-sm:hidden'>
                            <Link
                                to={`/jobs?companies=${encodeURIComponent(job.company)}`}
                                className='shrink-0 font-medium uppercase tracking-wide no-underline transition-colors hover:text-[var(--violet-deep)]'
                            >
                                {job.company}
                            </Link>
                            <span className='opacity-40'>·</span>
                        </span>
                    )}
                    {job.location ? (
                        <Link
                            to={`/jobs?locations=${encodeURIComponent(job.location)}`}
                            className='flex min-w-0 items-center gap-1 text-[var(--ink-soft)] no-underline transition-colors hover:text-[var(--violet-deep)]'
                        >
                            <MapPinIcon width={10} height={10} className='shrink-0' />
                            <span className='truncate max-sm:hidden'>{job.location}</span>
                            <span aria-hidden='true' className='truncate sm:hidden'>
                                {getCountry(job.location)}
                            </span>
                        </Link>
                    ) : (
                        <span className='flex min-w-0 items-center gap-1 text-[var(--ink-soft)]'>
                            <MapPinIcon width={10} height={10} className='shrink-0' />
                        </span>
                    )}
                </div>
            </div>

            <div className='flex shrink-0 items-center gap-2'>
                {showSalary && salary && <span className='hidden text-[12.5px] font-medium text-[var(--emerald)] sm:inline'>{salary}</span>}
                {formattedDate && (
                    <span
                        className={clsx(
                            'rounded-md px-[6px] py-0.5 text-[10px] font-medium',
                            formattedDate === 'New'
                                ? 'bg-[var(--brand-tint)] text-[var(--brand-deep)]'
                                : 'bg-[var(--paper-3)] text-[var(--ink-soft)]',
                        )}
                    >
                        {formattedDate}
                    </span>
                )}
                <div className='flex items-center gap-0.5 opacity-100 transition-opacity sm:opacity-80 sm:group-hover:opacity-100'>
                    <AppliedJobButton atsId={job.ats_id} name={job.title} company={job.company} variant='icon' />
                    <SaveJobButton atsId={job.ats_id} name={job.title} company={job.company} variant='icon' />
                </div>
            </div>
        </div>
    )
}
