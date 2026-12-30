import { useEffect } from 'react'
import { Navigate, Route, Routes, useLocation } from 'react-router'
import { installExternalLinkHandler } from '@/lib/external-links'
import { installReloadShortcut } from '@/lib/keyboard-shortcuts'
import LandingPage from '@/pages/page'
import JobsDirectoryPage from '@/pages/jobs/page'
import CompanyJobsPage from '@/pages/jobs/[company]/page'
import CompaniesDirectoryPage from '@/pages/companies/page'
import CompanyPage from '@/pages/company/page'
import WatchlistPage from '@/pages/watchlist/page'
import ManifestPage from '@/pages/manifest/page'
import NotFound from '@/pages/not-found/page'

function titleForPath(pathname: string): string {
    if (pathname === '/') return 'OpenApply'
    if (pathname.startsWith('/jobs/')) return 'Company Jobs | OpenApply'
    const titles: Record<string, string> = {
        '/jobs': 'Jobs | OpenApply',
        '/companies': 'Companies | OpenApply',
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
            <Route path='/saved' element={<Navigate to='/watchlist?tab=saved' replace />} />
            <Route path='/applied' element={<Navigate to='/watchlist?tab=applications' replace />} />
            <Route path='/watchlist' element={<WatchlistPage />} />
            <Route path='/manifest' element={<ManifestPage />} />
            <Route path='*' element={<NotFound />} />
        </Routes>
    )
}
