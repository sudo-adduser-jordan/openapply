'use client'

import { IS_STATIC_PARQUET } from '@/lib/data-source'
import { FreshnessDot } from './FreshnessDot'
import { TimeAgo } from './TimeAgo'

interface JobPageStatsClientProps {
    stats: {
        total_jobs: number
        total_companies: number
        ats_count: number
        jobs_24h: number
        updated_at?: string
    }
}

export function JobPageStatsClient({ stats }: JobPageStatsClientProps) {
    return (
        <>
            <span
                aria-hidden='true'
                className='inline-block mr-1 size-1.5 rounded-full align-middle'
                style={{ background: 'var(--c-blue)' }}
            />
            {stats.total_jobs.toLocaleString()} jobs
            <span className='mx-2 align-middle'>·</span>
            <span
                aria-hidden='true'
                className='inline-block mr-1 size-1.5 rounded-full align-middle'
                style={{ background: 'var(--c-violet)' }}
            />
            {stats.total_companies.toLocaleString()} companies
            <span className='mx-2 align-middle'>·</span>
            <span
                aria-hidden='true'
                className='inline-block mr-1 size-1.5 rounded-full align-middle'
                style={{ background: 'var(--c-amber)' }}
            />
            {stats.ats_count} ats
            {IS_STATIC_PARQUET && (
                <>
                    <span className='mx-2 align-middle'>·</span>
                    <span
                        aria-hidden='true'
                        className='inline-block mr-1 size-1.5 rounded-full align-middle'
                        style={{ background: 'var(--c-emerald)' }}
                    />
                    24h
                </>
            )}
            <span className='mx-2 align-middle'>·</span>
            <FreshnessDot iso={stats.updated_at} className='mr-1 size-1.5 align-middle' />
            {stats.updated_at ? (
                <>
                    Updated <TimeAgo iso={stats.updated_at} />
                </>
            ) : (
                'No data'
            )}
        </>
    )
}
