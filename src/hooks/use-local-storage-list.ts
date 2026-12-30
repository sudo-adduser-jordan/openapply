import { useState, useEffect, useCallback } from 'react'
import { logError } from '@/lib/logger'

const STORAGE_CHANGE_EVENT = 'openapply:local-storage-change'

function notifyStorageChange(storageKey: string): void {
    if (typeof window === 'undefined') return
    window.dispatchEvent(new CustomEvent(STORAGE_CHANGE_EVENT, { detail: storageKey }))
}

function readList<T>(storageKey: string, validate: (item: unknown) => item is T): T[] {
    if (typeof window === 'undefined') return []
    try {
        const stored = localStorage.getItem(storageKey)
        if (!stored) return []
        const parsed = JSON.parse(stored)
        if (Array.isArray(parsed)) return parsed.filter(validate)
        return []
    } catch {
        return []
    }
}

export function useLocalStorageList<T extends { ats_id: string }>(storageKey: string, validate: (item: unknown) => item is T) {
    const [items, setItems] = useState<T[]>(() => readList(storageKey, validate))

    const ids = items.map((j) => j.ats_id)

    const refresh = useCallback(() => {
        setItems(readList(storageKey, validate))
    }, [storageKey, validate])

    useEffect(() => {
        const handleStorageChange = (e: StorageEvent) => {
            if (e.key === storageKey) refresh()
        }
        const handleLocalChange = (e: Event) => {
            if ((e as CustomEvent<string>).detail === storageKey) refresh()
        }
        window.addEventListener('storage', handleStorageChange)
        window.addEventListener(STORAGE_CHANGE_EVENT, handleLocalChange)
        return () => {
            window.removeEventListener('storage', handleStorageChange)
            window.removeEventListener(STORAGE_CHANGE_EVENT, handleLocalChange)
        }
    }, [storageKey, refresh])

    const saveOne = useCallback(
        (item: T) => {
            if (typeof window === 'undefined') return
            try {
                const current = readList(storageKey, validate)
                const map = new Map(current.map((j) => [j.ats_id, j]))
                map.set(item.ats_id, item)
                localStorage.setItem(storageKey, JSON.stringify(Array.from(map.values())))
                refresh()
                notifyStorageChange(storageKey)
            } catch (error) {
                logError('local_storage_write', error, {
                    operation: 'save',
                    storage_key: storageKey,
                    item_id: item.ats_id,
                })
            }
        },
        [storageKey, validate, refresh],
    )

    const removeOne = useCallback(
        (atsId: string) => {
            if (typeof window === 'undefined') return
            try {
                const current = readList(storageKey, validate)
                const filtered = current.filter((job) => job.ats_id !== atsId)
                localStorage.setItem(storageKey, JSON.stringify(filtered))
                refresh()
                notifyStorageChange(storageKey)
            } catch (error) {
                logError('local_storage_write', error, {
                    operation: 'remove',
                    storage_key: storageKey,
                    item_id: atsId,
                })
            }
        },
        [storageKey, validate, refresh],
    )

    const clearAll = useCallback(() => {
        if (typeof window === 'undefined') return
        try {
            localStorage.removeItem(storageKey)
            refresh()
            notifyStorageChange(storageKey)
        } catch (error) {
            logError('local_storage_write', error, {
                operation: 'clear',
                storage_key: storageKey,
            })
        }
    }, [storageKey, refresh])

    return { items, ids, saveOne, removeOne, clearAll, refresh }
}
