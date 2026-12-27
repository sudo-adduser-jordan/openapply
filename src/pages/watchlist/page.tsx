import { PageHeader } from '@/components/PageHeader'
import { Footer } from '@/components/Footer'
import { WatchlistContent } from '@/components/WatchlistContent'
import { JobsAndWatchlistsGate } from '@/components/DataGate'

export default function WatchlistPage() {
    return (
        <JobsAndWatchlistsGate>
            {(jobs, watchlistCategories) => (
                <div className='viewport-scroll flex h-dvh flex-col overflow-y-auto bg-[var(--bg)] text-[var(--ink)]'>
                    <PageHeader />

                    <main className='mx-auto w-full max-w-5xl px-6 pb-16 pt-8 max-sm:px-4'>
                        <div className='mb-6'>
                            <h1 className='text-3xl font-semibold tracking-tight md:text-4xl'>Watchlists</h1>
                            <p className='mt-1 text-[14px] text-[var(--ink-mute)]'>
                                Companies you&apos;re tracking — browse their latest openings
                            </p>
                        </div>

                        <WatchlistContent jobs={jobs} watchlistCategories={watchlistCategories} />
                    </main>

                    <Footer />
                </div>
            )}
        </JobsAndWatchlistsGate>
    )
}
