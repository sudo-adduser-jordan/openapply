;(function () {
    var stored = null
    try {
        stored = localStorage.getItem('theme')
    } catch (error) {
        stored = null
    }
    if (stored !== 'light' && stored !== 'dark') {
        stored = null
    }

    var meta = document.querySelector('meta[name="color-scheme"]')
    if (meta) {
        meta.setAttribute('content', stored || 'light dark')
    }

    var resolved = stored
    if (!resolved) {
        try {
            resolved = window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark'
        } catch (error) {
            resolved = 'dark'
        }
    }
    document.documentElement.setAttribute('data-theme', resolved)
    var themeColor = document.querySelector('meta[name="theme-color"]')
    if (themeColor) {
        themeColor.setAttribute('content', resolved === 'light' ? '#efebe3' : '#050506')
    }
})()
