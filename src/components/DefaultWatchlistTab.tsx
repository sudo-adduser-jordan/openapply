'use client'

import clsx from 'clsx'

interface DefaultWatchlistTabProps {
    label: string
    count: number
    isActive: boolean
    onSelect: () => void
}

export function DefaultWatchlistTab({ label, count, isActive, onSelect }: DefaultWatchlistTabProps) {
    return (
        <button
            type='button'
            onClick={onSelect}
            aria-label={`${label} ${count}`}
            aria-pressed={isActive}
            className={clsx(
                'inline-flex shrink-0 cursor-pointer items-center gap-1.5 whitespace-nowrap rounded-md border px-3 py-1 text-[12px] font-medium transition-colors focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[color:var(--brand)]',
                isActive
                    ? 'border-blue-500/30 bg-blue-500/20 text-blue-400'
                    : 'border-[var(--line)] bg-[var(--paper-3)] text-[var(--ink-soft)] hover:bg-[var(--hover-bg)]',
            )}
        >
            <span>{label}</span>
            <span className={clsx('text-[10px]', isActive ? 'text-blue-400/70' : 'text-[var(--ink-mute)]')}>{count}</span>
        </button>
    )
}
