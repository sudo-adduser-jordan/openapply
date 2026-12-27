'use client'

import { useState, useCallback, useEffect, useId, useRef } from 'react'
import { Link } from 'react-router'
import { OpenApplyLockup } from './OpenApplyLogo'
import { IconNavLinks, MOBILE_NAV_ITEMS } from './IconNavLinks'
import { ThemeToggle } from './ThemeToggle'
import { supportsPopover } from '@/lib/popover'
import { XIcon, MenuIcon } from './icons'
import { CollectionStatusBar } from './CollectionStatusBar'

interface PageHeaderProps {
    rightAction?: React.ReactNode
    /** Show the icon-nav (Companies / Jobs / Watchlists / etc.) on the right. Default true. */
    showNav?: boolean
    /** Show the compact collection progress strip while a collection is running. Default true. */
    showCollectionProgress?: boolean
}

const cn = (...c: (string | false | undefined)[]) => c.filter(Boolean).join(' ')

/* Page chrome — 1:1 with the landing/viewer HeaderIconNav, in the design
 * system's dark palette. The logo links home. */
export function PageHeader({ rightAction, showNav = true, showCollectionProgress = true }: PageHeaderProps) {
    const [menuOpen, setMenuOpen] = useState(false)
    const menuRef = useRef<HTMLDivElement>(null)
    const headerRef = useRef<HTMLElement>(null)
    const menuId = useId()

    const closeMenu = useCallback(() => setMenuOpen(false), [])

    useEffect(() => {
        const header = headerRef.current
        if (!header) return
        const updateHeight = () => {
            document.documentElement.style.setProperty(
                '--header-height',
                `${Math.round(header.getBoundingClientRect().height)}px`,
            )
        }
        updateHeight()
        const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(updateHeight)
        observer?.observe(header)
        window.addEventListener('resize', updateHeight)
        window.visualViewport?.addEventListener('resize', updateHeight)
        return () => {
            observer?.disconnect()
            window.removeEventListener('resize', updateHeight)
            window.visualViewport?.removeEventListener('resize', updateHeight)
        }
    }, [])

    useEffect(() => {
        if (!menuOpen) return
        const menu = menuRef.current
        const handleKeyDown = (e: KeyboardEvent) => {
            if (e.key === 'Escape') closeMenu()
        }
        document.addEventListener('keydown', handleKeyDown)
        if (!menu || !supportsPopover()) {
            return () => document.removeEventListener('keydown', handleKeyDown)
        }
        try {
            if (!menu.matches(':popover-open')) menu.showPopover()
        } catch {
            // Fall back to the fixed-positioned panel if the API is unavailable.
        }
        const handleToggle = (event: Event) => {
            const state = (event as Event & { newState?: string }).newState
            if (state === 'closed') closeMenu()
        }
        menu.addEventListener('toggle', handleToggle)
        return () => {
            document.removeEventListener('keydown', handleKeyDown)
            menu.removeEventListener('toggle', handleToggle)
            try {
                if (menu.matches(':popover-open')) menu.hidePopover()
            } catch {
                // Ignore cleanup errors from unsupported popover states.
            }
        }
    }, [menuOpen, closeMenu])

    return (
        <header
            ref={headerRef}
            className='app-header lab-header sticky top-0 z-50 border-b border-dotted border-[var(--line)] bg-[color:var(--shell)]/90 px-6 py-3.5 backdrop-blur-md'
        >
            <div className='flex items-center justify-between gap-6'>
                <Link
                    to='/'
                    aria-label='OpenApply home'
                    className='inline-flex items-center rounded-md transition-opacity hover:opacity-80 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[color:var(--brand)]'
                >
                    <OpenApplyLockup size={20} />
                </Link>
                <div className='flex items-center gap-1'>
                    {rightAction && <div className='mr-2'>{rightAction}</div>}
                    {showNav && (
                        <nav className='hidden items-center gap-1 md:flex' aria-label='Main navigation'>
                            <IconNavLinks />
                        </nav>
                    )}
                    {showNav && (
                        <button
                            type='button'
                            onClick={() => setMenuOpen((prev) => !prev)}
                            className='inline-flex size-9 items-center justify-center rounded-md text-[var(--ink-mute)] transition-colors hover:bg-[var(--paper-3)] hover:text-[var(--ink)] md:hidden'
                            aria-label={menuOpen ? 'Close menu' : 'Open menu'}
                            aria-expanded={menuOpen}
                            aria-controls={menuId}
                        >
                            {menuOpen ? <XIcon width={20} height={20} /> : <MenuIcon width={20} height={20} />}
                        </button>
                    )}
                    <ThemeToggle />
                </div>
            </div>

            {showCollectionProgress && <CollectionStatusBar />}

            {menuOpen && showNav && (
                <>
                    <div className='fixed inset-0 z-40 bg-black/40 md:hidden' onClick={closeMenu} aria-hidden='true' />
                    <div
                        ref={menuRef}
                        id={menuId}
                        {...(supportsPopover() ? { popover: 'auto' as const } : {})}
                        className='mobile-nav-panel fixed bottom-auto left-0 right-0 z-50 m-0 h-auto overflow-y-auto border-b-2 border-dotted border-[var(--line-strong)] bg-[var(--shell)] px-4 py-4 shadow-xl md:hidden'
                    >
                        <nav className='flex flex-col gap-1' aria-label='Mobile navigation'>
                            {MOBILE_NAV_ITEMS.map((item) => {
                                const linkClass = cn(
                                    'flex items-center gap-3 rounded-xl px-4 py-3 text-[15px] font-medium transition-colors',
                                    'text-[var(--ink-soft)] hover:bg-[var(--paper-3)] hover:text-[var(--ink)]',
                                )
                                const inner = (
                                    <>
                                        {item.icon && <item.icon className={cn('size-5', item.iconClass)} />}
                                        {item.label}
                                    </>
                                )
                                return item.internal ? (
                                    <Link key={item.label} to={item.href} className={linkClass} onClick={closeMenu}>
                                        {inner}
                                    </Link>
                                ) : (
                                    <a
                                        key={item.label}
                                        href={item.href}
                                        target='_blank'
                                        rel='noopener noreferrer'
                                        className={linkClass}
                                        onClick={closeMenu}
                                    >
                                        {inner}
                                    </a>
                                )
                            })}
                        </nav>
                    </div>
                </>
            )}
        </header>
    )
}
