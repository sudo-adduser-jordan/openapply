import { useEffect } from 'react'
import { Route, Routes, useLocation } from 'react-router'
import { installExternalLinkHandler } from '@/lib/external-links'
import { installReloadShortcut } from '@/lib/keyboard-shortcuts'
import LandingPage from '@/pages/page'
import JobsDirectoryPage from '@/pages/jobs/page'
import CompanyJobsPage from '@/pages/jobs/[company]/page'
import CompaniesDirectoryPage from '@/pages/companies/page'
import CompanyPage from '@/pages/company/page'
import SavedJobsPage from '@/pages/saved/page'
import AppliedJobsPage from '@/pages/applied/page'
import WatchlistPage from '@/pages/watchlist/page'
import ManifestPage from '@/pages/manifest/page'
import NotFound from '@/pages/not-found/page'

function titleForPath(pathname: string): string {
    if (pathname === '/') return 'OpenApply'
    if (pathname.startsWith('/jobs/')) return 'Company Jobs | OpenApply'
    const titles: Record<string, string> = {
        '/jobs': 'Jobs | OpenApply',
        '/companies': 'Companies | OpenApply',
        '/saved': 'Saved Jobs | OpenApply',
        '/applied': 'Applied Jobs | OpenApply',
        '/watchlist': 'Watchlists | OpenApply',
        '/manifest': 'Manifest | OpenApply',
    }
    return titles[pathname] ?? 'OpenApply'
}

export default function App() {
    const { pathname } = useLocation()

    useEffect(() => {
        document.title = titleForPath(pathname)
    }, [pathname])

    useEffect(() => installExternalLinkHandler(), [])

    useEffect(() => installReloadShortcut(), [])

    return (
        <Routes>
            <Route path='/' element={<LandingPage />} />
            <Route path='/jobs' element={<JobsDirectoryPage />} />
            <Route path='/jobs/:company' element={<CompanyJobsPage />} />
            <Route path='/companies' element={<CompaniesDirectoryPage />} />
            <Route path='/company' element={<CompanyPage />} />
            <Route path='/saved' element={<SavedJobsPage />} />
            <Route path='/applied' element={<AppliedJobsPage />} />
            <Route path='/watchlist' element={<WatchlistPage />} />
            <Route path='/manifest' element={<ManifestPage />} />
            <Route path='*' element={<NotFound />} />
        </Routes>
    )
}
