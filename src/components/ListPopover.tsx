'use client'

import { useEffect, type RefObject } from 'react'
import clsx from 'clsx'
import { ListNameInput } from '@/components/ListNameInput'
import { supportsPopover } from '@/lib/popover'
import { StarIcon, PlusIcon } from './icons'

interface ListPopoverProps {
    id: string
    popoverRef: RefObject<HTMLDivElement | null>
    anchorRef: RefObject<HTMLDivElement | null>
    watchlists: { id: string; name: string }[]
    isInList: (name: string, listId: string) => boolean
    name: string
    activeListId: string | null
    creating: boolean
    newListName: string
    setNewListName: (value: string) => void
    handleListToggle: (listId: string) => void
    handleCreateList: () => void
    setCreating: (value: boolean) => void
    onClose: () => void
}

export function ListPopover({
    id,
    popoverRef,
    anchorRef,
    watchlists,
    isInList,
    name,
    activeListId,
    creating,
    newListName,
    setNewListName,
    handleListToggle,
    handleCreateList,
    setCreating,
    onClose,
}: ListPopoverProps) {
    const nativePopover = supportsPopover()

    useEffect(() => {
        const popover = popoverRef.current
        if (!popover) return
        const handleKeyDown = (event: KeyboardEvent) => {
            if (event.key === 'Escape') onClose()
        }
        document.addEventListener('keydown', handleKeyDown)
        if (!nativePopover) {
            return () => document.removeEventListener('keydown', handleKeyDown)
        }

        const updatePosition = () => {
            const anchor = anchorRef.current
            if (!anchor) return
            const rect = anchor.getBoundingClientRect()
            const viewport = window.visualViewport
            const viewportWidth = viewport?.width ?? window.innerWidth
            const viewportHeight = viewport?.height ?? window.innerHeight
            const viewportLeft = viewport?.offsetLeft ?? 0
            const viewportTop = viewport?.offsetTop ?? 0
            const edge = 8
            const width = Math.min(popover.offsetWidth || 200, viewportWidth - edge * 2)
            const anchorRight = rect.right - viewportLeft
            const right = Math.min(
                Math.max(edge, viewportWidth - anchorRight),
                Math.max(edge, viewportWidth - width - edge),
            )
            const top = rect.bottom + 6
            const maxHeight = Math.max(120, viewportHeight - (top - viewportTop) - edge)
            popover.style.position = 'fixed'
            popover.style.top = `${top}px`
            popover.style.right = `${right}px`
            popover.style.bottom = 'auto'
            popover.style.left = 'auto'
            popover.style.margin = '0'
            popover.style.maxWidth = `${viewportWidth - edge * 2}px`
            popover.style.maxHeight = `${maxHeight}px`
            popover.style.overflowY = 'auto'
        }
        updatePosition()
        try {
            if (!popover.matches(':popover-open')) popover.showPopover()
        } catch {
            // Fall back to the CSS-positioned popover if the API is unavailable.
        }
        const handleToggle = (event: Event) => {
            const state = (event as Event & { newState?: string }).newState
            if (state === 'closed') onClose()
        }
        popover.addEventListener('toggle', handleToggle)
        window.addEventListener('resize', updatePosition)
        window.addEventListener('scroll', updatePosition, true)
        window.visualViewport?.addEventListener('resize', updatePosition)
        window.visualViewport?.addEventListener('scroll', updatePosition)
        return () => {
            document.removeEventListener('keydown', handleKeyDown)
            popover.removeEventListener('toggle', handleToggle)
            window.removeEventListener('resize', updatePosition)
            window.removeEventListener('scroll', updatePosition, true)
            window.visualViewport?.removeEventListener('resize', updatePosition)
            window.visualViewport?.removeEventListener('scroll', updatePosition)
            try {
                if (popover.matches(':popover-open')) popover.hidePopover()
            } catch {
                // Ignore cleanup errors from unsupported popover states.
            }
        }
    }, [anchorRef, nativePopover, onClose, popoverRef])

    return (
        <div
            ref={popoverRef}
            id={id}
            {...(nativePopover ? { popover: 'auto' as const } : {})}
            role='group'
            aria-label='Watchlists'
            className={clsx(
                'z-50 min-w-[200px] rounded-xl border border-[var(--line)] bg-[var(--paper-3)] shadow-xl',
                !nativePopover && 'absolute right-0 top-full mt-1.5',
            )}
        >
            <div className='px-3 py-2 text-[11px] font-medium uppercase tracking-wider text-[var(--ink-mute)]'>Watchlists</div>
            <div className='max-h-[200px] overflow-y-auto'>
                {watchlists.map((list) => {
                    const inList = isInList(name, list.id)
                    return (
                        <button
                            key={list.id}
                            type='button'
                            onClick={(e) => {
                                e.preventDefault()
                                e.stopPropagation()
                                handleListToggle(list.id)
                                onClose()
                            }}
                            className='flex min-h-6 w-full items-center gap-2 px-3 py-1.5 text-left text-[13px] text-[var(--ink)] transition-colors hover:bg-[var(--hover-bg)]'
                        >
                            <StarIcon
                                width={12}
                                height={12}
                                fill={inList ? 'currentColor' : 'none'}
                                stroke='currentColor'
                                strokeWidth={2}
                                strokeLinecap='round'
                                strokeLinejoin='round'
                                className={clsx('shrink-0', inList ? 'text-blue-400' : 'text-[var(--ink-mute)]')}
                            />
                            <span className='flex-1 truncate'>{list.name}</span>
                            {list.id === activeListId && <span className='text-[10px] text-[var(--ink-mute)]'>Active</span>}
                        </button>
                    )
                })}
            </div>
            {creating ? (
                <div className='border-t border-[var(--line)] px-3 py-2'>
                    <ListNameInput
                        value={newListName}
                        onChange={setNewListName}
                        onCreate={handleCreateList}
                        onCancel={() => {
                            setCreating(false)
                            setNewListName('')
                        }}
                        autoFocus
                        className='w-full rounded-md border border-[var(--line)] bg-[var(--bg)] px-2 py-1 text-[12px] text-[var(--ink)] placeholder:text-[var(--ink-mute)] outline-none focus:border-blue-400/50'
                    />
                    <div className='mt-1.5 flex justify-end gap-1.5'>
                        <button
                            type='button'
                            onClick={(e) => {
                                e.preventDefault()
                                e.stopPropagation()
                                setCreating(false)
                                setNewListName('')
                            }}
                            className='min-h-6 rounded-md px-2 py-0.5 text-[11px] text-[var(--ink-mute)] transition-colors hover:text-[var(--ink)]'
                        >
                            Cancel
                        </button>
                        <button
                            type='button'
                            onClick={(e) => {
                                e.preventDefault()
                                e.stopPropagation()
                                handleCreateList()
                            }}
                            disabled={!newListName.trim()}
                            className='min-h-6 rounded-md bg-blue-500/60 px-2 py-0.5 text-[11px] font-medium text-white transition-colors hover:bg-blue-500/80 disabled:opacity-40'
                        >
                            Create
                        </button>
                    </div>
                </div>
            ) : (
                <button
                    type='button'
                    onClick={(e) => {
                        e.preventDefault()
                        e.stopPropagation()
                        setCreating(true)
                    }}
                    className='flex min-h-6 w-full items-center gap-2 rounded-b-xl border-t border-[var(--line)] px-3 py-2 text-[12px] text-[var(--ink-mute)] transition-colors hover:bg-[var(--hover-bg)] hover:text-[var(--ink)]'
                >
                    <PlusIcon width={12} height={12} />
                    New List
                </button>
            )}
        </div>
    )
}
