import { useState } from 'react'
import { PageHeader } from '@/components/PageHeader'
import { Footer } from '@/components/Footer'
import { CompanyJobsClient } from '@/components/CompanyJobsClient'
import { JobPageStatsClient } from '@/components/JobPageStatsClient'
import { computeManifestStats } from '@/utils/client-manifest'
import { JobsGate } from '@/components/DataGate'

export default function CompanyJobsPage() {
    const [now] = useState(() => Date.now())
    return (
        <JobsGate>
            {(jobs) => {
                const stats = computeManifestStats(jobs)
                return (
                    <div className='viewport-scroll flex h-dvh flex-col overflow-y-auto bg-[var(--bg)] text-[var(--ink)]'>
                        <PageHeader />

                        <main className='mx-auto w-full max-w-5xl space-y-8 px-6 pb-16 pt-8 max-sm:px-4'>
                            <header>
                                <h1 className='text-3xl font-semibold uppercase tracking-tight md:text-4xl'>
                                    Company Jobs
                                    <span className='ml-3 text-sm font-normal text-[var(--ink-soft)]'>
                                        <JobPageStatsClient stats={stats} />
                                    </span>
                                </h1>
                            </header>

                            <CompanyJobsClient jobs={jobs} now={now} />
                        </main>

                        <Footer />
                    </div>
                )
            }}
        </JobsGate>
    )
}
