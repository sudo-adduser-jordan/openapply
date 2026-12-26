import { useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { getOpenatsProgress } from '@/lib/backend'
import type { OpenatsProgress } from '@/types'

export function useOpenatsProgress(): OpenatsProgress | null {
    const [progress, setProgress] = useState<OpenatsProgress | null>(null)

    useEffect(() => {
        let cancelled = false
        let receivedEvent = false
        let unlisten: (() => void) | undefined
        listen<OpenatsProgress>('openats-progress', (event) => {
            if (cancelled) return
            receivedEvent = true
            setProgress(event.payload)
        })
            .then((fn) => {
                if (cancelled) fn()
                else unlisten = fn
            })
            .catch(() => undefined)
        getOpenatsProgress()
            .then((snapshot) => {
                if (!cancelled && !receivedEvent && snapshot) setProgress(snapshot)
            })
            .catch(() => undefined)
        return () => {
            cancelled = true
            unlisten?.()
        }
    }, [])

    return progress
}
