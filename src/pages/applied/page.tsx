import { PageHeader } from '@/components/PageHeader'
import { Footer } from '@/components/Footer'
import { AppliedJobsList } from '@/components/AppliedJobsList'
import { JobsGate } from '@/components/DataGate'

export default function AppliedJobsPage() {
    return (
        <JobsGate>
            {(jobs) => (
                <div className='viewport-scroll flex h-dvh flex-col overflow-y-auto bg-[var(--bg)] text-[var(--ink)]'>
                    <PageHeader />

                    <main className='mx-auto w-full max-w-5xl px-6 pb-16 pt-8 max-sm:px-4'>
                        <div className='mb-6'>
                            <h1 className='text-3xl font-semibold tracking-tight md:text-4xl'>Applied jobs</h1>
                        </div>

                        <AppliedJobsList jobs={jobs} />
                    </main>

                    <Footer />
                </div>
            )}
        </JobsGate>
    )
}
