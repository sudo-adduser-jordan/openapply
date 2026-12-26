import { useCallback, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { getOpenatsProgress } from '@/lib/backend'
import type { OpenatsProgress } from '@/types'

function progressKey(progress: OpenatsProgress): string {
    return progress.job_id != null ? String(progress.job_id) : 'default'
}

function latestProgress(progressById: Record<string, OpenatsProgress>): OpenatsProgress | null {
    const values = Object.values(progressById)
    for (let index = values.length - 1; index >= 0; index -= 1) {
        if (!values[index].done) return values[index]
    }
    return values[values.length - 1] ?? null
}

export function useOpenatsProgress(): OpenatsProgress | null {
    const [progressById, setProgressById] = useState<Record<string, OpenatsProgress>>({})
    const applyProgress = useCallback((progress: OpenatsProgress) => {
        const key = progressKey(progress)
        setProgressById((previous) => ({ ...previous, [key]: progress }))
    }, [])

    useEffect(() => {
        let cancelled = false
        let unlisten: (() => void) | undefined
        let receivedEvent = false
        listen<OpenatsProgress>('openats-progress', (event) => {
            if (cancelled) return
            receivedEvent = true
            applyProgress(event.payload)
        })
            .then((fn) => {
                if (cancelled) fn()
                else unlisten = fn
            })
            .catch(() => undefined)
        getOpenatsProgress()
            .then((snapshot) => {
                if (!cancelled && !receivedEvent && snapshot) applyProgress(snapshot)
            })
            .catch(() => undefined)
        return () => {
            cancelled = true
            unlisten?.()
        }
    }, [applyProgress])

    return latestProgress(progressById)
}
