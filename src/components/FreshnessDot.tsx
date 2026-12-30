'use client'

import { useEffect, useState } from 'react'
import { getUpdateFreshness, type UpdateFreshness } from '@/utils/freshness'

const colors: Record<UpdateFreshness, string> = {
    fresh: 'var(--c-emerald)',
    stale: 'var(--c-amber)',
    old: 'var(--c-rose)',
}

export function FreshnessDot({
    iso,
    className = 'h-1.5 w-1.5',
}: {
    iso?: string | null
    className?: string
}) {
    const [now, setNow] = useState(() => Date.now())

    useEffect(() => {
        const id = setInterval(() => setNow(Date.now()), 60000)
        return () => clearInterval(id)
    }, [])

    const freshness = getUpdateFreshness(iso, now)

    return (
        <span
            aria-hidden='true'
            data-freshness={freshness}
            className={`inline-block rounded-full ${className}`}
            style={{ background: colors[freshness] }}
        />
    )
}
