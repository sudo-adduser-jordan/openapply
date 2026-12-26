import { useCallback, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { getOpenatsQueue } from '@/lib/backend'
import type { OpenatsQueueSnapshot } from '@/types'

export function useOpenatsQueue() {
    const [queue, setQueue] = useState<OpenatsQueueSnapshot | null>(null)
    const applySnapshot = useCallback((snapshot: OpenatsQueueSnapshot) => {
        setQueue((previous) => {
            if (previous && snapshot.revision < previous.revision) return previous
            return snapshot
        })
    }, [])

    useEffect(() => {
        let cancelled = false
        let unlisten: (() => void) | undefined
        let receivedEvent = false
        listen<OpenatsQueueSnapshot>('openats-queue', (event) => {
            if (cancelled) return
            receivedEvent = true
            applySnapshot(event.payload)
        })
            .then((fn) => {
                if (cancelled) fn()
                else unlisten = fn
            })
            .catch(() => undefined)
        getOpenatsQueue()
            .then((snapshot) => {
                if (!cancelled && !receivedEvent) applySnapshot(snapshot)
            })
            .catch(() => undefined)
        return () => {
            cancelled = true
            unlisten?.()
        }
    }, [applySnapshot])

    return { queue, applySnapshot }
}
