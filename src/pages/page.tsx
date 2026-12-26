import { Link } from 'react-router'
import { PageHeader } from '@/components/PageHeader'
import { Footer } from '@/components/Footer'
import { GithubIcon, ArrowRightIcon } from '@/components/icons'

export default function LandingPage() {
    return (
        <div className='flex h-screen flex-col overflow-y-auto bg-[var(--bg)] text-[var(--ink)]'>
            <PageHeader />

            <main className='relative flex flex-1 items-center justify-center overflow-hidden'>
                <div className='overflow-hidden bg-transparent px-6'>
                    <div className='relative z-20 mx-auto max-w-[720px] text-center'>
                        <h1 className='text-[clamp(38px,6vw,76px)] font-semibold leading-[1.04] tracking-[-0.03em] text-[color:var(--ink)]'>
                            Explore, search, and find <span className='text-[color:var(--brand-deep)]'>your next job.</span>
                        </h1>

                        <div className='mt-7 flex flex-wrap items-center justify-center gap-3'>
                            <Link
                                to='/jobs'
                                autoFocus
                                className='group inline-flex items-center gap-2 rounded-full bg-[color:var(--brand)] px-6 py-3 text-[15px] font-semibold text-white transition-colors hover:bg-[color:var(--brand-deep)]'
                            >
                                Apply Now
                                <ArrowRightIcon className='size-4 transition-transform group-hover:translate-x-1' aria-hidden='true' />
                            </Link>
                            <a
                                href='https://github.com/kalil0321/stapply'
                                target='_blank'
                                rel='noopener noreferrer'
                                className='inline-flex items-center gap-2 rounded-full px-5 py-3 text-[14px] font-medium transition-colors text-[color:var(--ink-soft)] hover:bg-[color:var(--paper-3)]'
                            >
                                <GithubIcon className='size-4' aria-hidden='true' />
                                View on GitHub
                            </a>
                        </div>
                    </div>
                </div>
            </main>

            <Footer />
        </div>
    )
}
