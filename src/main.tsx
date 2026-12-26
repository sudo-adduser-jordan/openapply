import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { HashRouter } from 'react-router'
import '@fontsource/fredoka/latin-400.css'
import '@fontsource/urbanist/latin-400.css'
import '@fontsource/urbanist/latin-500.css'
import '@fontsource/urbanist/latin-600.css'
import '@fontsource/urbanist/latin-700.css'
import '@/globals.css'
import App from '@/App'
import { DataProvider } from '@/data/DataProvider'

function initializeTheme() {
    try {
        let theme = localStorage.getItem('theme')
        if (!theme) {
            theme = window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark'
        }
        document.documentElement.setAttribute('data-theme', theme)
    } catch {
        document.documentElement.setAttribute('data-theme', 'dark')
    }
}

initializeTheme()

createRoot(document.getElementById('root')!).render(
    <StrictMode>
        <HashRouter>
            <DataProvider>
                <App />
            </DataProvider>
        </HashRouter>
    </StrictMode>,
)
