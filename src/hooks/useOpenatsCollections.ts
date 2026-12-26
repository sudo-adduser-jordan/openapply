import { useCallback, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { getOpenatsCollections } from '@/lib/backend'
import type { OpenatsCollectionsSnapshot, OpenatsProgress } from '@/types'

export function useOpenatsCollections() {
    const [collections, setCollections] = useState<OpenatsCollectionsSnapshot | null>(null)
    const applySnapshot = useCallback((snapshot: OpenatsCollectionsSnapshot) => {
        setCollections((previous) => {
            if (previous && snapshot.revision <= previous.revision) return previous
            return snapshot
        })
    }, [])

    useEffect(() => {
        let cancelled = false
        const unlisteners: Array<() => void> = []
        listen<OpenatsCollectionsSnapshot>('openats-collections', (event) => {
            if (cancelled) return
            applySnapshot(event.payload)
        })
            .then((fn) => {
                if (cancelled) fn()
                else unlisteners.push(fn)
            })
            .catch(() => undefined)
        listen<OpenatsProgress>('openats-progress', (event) => {
            if (cancelled) return
            const progress = event.payload
            setCollections((previous) => {
                if (!previous) return previous
                const targetId =
                    progress.job_id != null
                        ? progress.job_id
                        : previous.active.length === 1
                          ? previous.active[0].id
                          : null
                if (targetId == null || !previous.active.some((job) => job.id === targetId)) {
                    return previous
                }
                return {
                    ...previous,
                    active: previous.active.map((job) =>
                        job.id === targetId
                            ? { ...job, paused: Boolean(progress.paused), progress }
                            : job,
                    ),
                }
            })
        })
            .then((fn) => {
                if (cancelled) fn()
                else unlisteners.push(fn)
            })
            .catch(() => undefined)
        getOpenatsCollections()
            .then((snapshot) => {
                if (!cancelled) applySnapshot(snapshot)
            })
            .catch(() => undefined)
        return () => {
            cancelled = true
            for (const unlisten of unlisteners) unlisten()
        }
    }, [applySnapshot])

    return { collections, applySnapshot }
}
