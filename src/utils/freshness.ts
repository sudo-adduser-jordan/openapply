const HOUR_MS = 60 * 60 * 1000
const DAY_MS = 24 * HOUR_MS

export type UpdateFreshness = 'fresh' | 'stale' | 'old'

export function getUpdateFreshness(iso: string | null | undefined, now = Date.now()): UpdateFreshness {
    if (!iso) return 'old'
    const timestamp = Date.parse(iso)
    if (Number.isNaN(timestamp)) return 'old'
    const age = now - timestamp
    if (age < DAY_MS) return 'fresh'
    if (age <= 3 * DAY_MS) return 'stale'
    return 'old'
}
