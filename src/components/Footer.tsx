import { IconNavLinks, FOOTER_NAV_ITEMS } from './IconNavLinks'

/* Minimal footer — mirrors the landing/viewer FooterMinimal.
 * Use inside a flex-col page container so mt-auto pins it to the bottom on short pages. */
export function Footer() {
    return (
        <footer className='app-footer lab-header mt-auto border-t-2 border-dotted border-[color:var(--line-strong)] bg-[color:var(--shell)] px-6 py-3.5'>
            <div className='flex flex-wrap items-center justify-between gap-x-6 gap-y-3'>
                <div className='flex items-center gap-2'>
                    <nav className='flex items-center gap-1'>
                        <IconNavLinks items={FOOTER_NAV_ITEMS} />
                    </nav>
                </div>
                <div className='flex items-center gap-3'>
                    <span className='text-[13px] text-[color:var(--ink-soft)]'>2026 © Jordan</span>
                </div>
            </div>
        </footer>
    )
}
