'use client'

import clsx from 'clsx'
import { Checkmark, PencilIcon, XIcon } from './icons'

interface ListTabProps {
    list: { id: string; name: string }
    isActive: boolean
    count: number
    isRenaming: boolean
    renameValue: string
    onRenameChange: (value: string) => void
    onFinishRename: () => void
    onCancelRename: () => void
    onSelect: () => void
    onStartRename: () => void
    showDelete: boolean
    onConfirmDelete: () => void
    onCancelDelete: () => void
    onDelete: () => void
}

const DEFAULT_LIST_ID = 'default'

export function ListTab({
    list,
    isActive,
    count,
    isRenaming,
    renameValue,
    onRenameChange,
    onFinishRename,
    onCancelRename,
    onSelect,
    onStartRename,
    showDelete,
    onConfirmDelete,
    onCancelDelete,
    onDelete,
}: ListTabProps) {
    return (
        <div className='relative shrink-0'>
            {isRenaming ? (
                <div className='flex items-center gap-1 rounded-md border border-blue-400/50 bg-[var(--bg)] px-2 py-1'>
                    <input
                        type='text'
                        aria-label={`Rename ${list.name}`}
                        value={renameValue}
                        onChange={(e) => onRenameChange(e.target.value)}
                        onKeyDown={(e) => {
                            if (e.key === 'Enter') {
                                e.preventDefault()
                                if (e.nativeEvent.isComposing || e.keyCode === 229) return
                                onFinishRename()
                            }
                            if (e.key === 'Escape') onCancelRename()
                        }}
                        onBlur={onFinishRename}
                        className='w-24 bg-transparent text-[12px] text-[var(--ink)] outline-none placeholder:text-[var(--ink-mute)]'
                        placeholder='List name'
                    />
                    <button
                        type='button'
                        aria-label={`Save ${list.name}`}
                        onMouseDown={(e) => e.preventDefault()}
                        onClick={onFinishRename}
                        className='grid size-6 place-items-center rounded text-[var(--ink-mute)] transition-colors hover:text-[var(--ink)]'
                    >
                        <Checkmark width={12} height={12} />
                    </button>
                </div>
            ) : (
                <div
                    className={clsx(
                        'group relative inline-flex items-center rounded-md border text-[12px] font-medium transition-colors whitespace-nowrap',
                        isActive
                            ? 'bg-blue-500/20 text-blue-400 border-blue-500/30'
                            : 'bg-[var(--paper-3)] text-[var(--ink-soft)] border-[var(--line)] hover:bg-[var(--hover-bg)]',
                    )}
                >
                    <button
                        type='button'
                        onClick={onSelect}
                        aria-pressed={isActive}
                        className='inline-flex items-center gap-1.5 rounded-md px-3 py-1 transition-colors focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[color:var(--brand)]'
                    >
                        <span>{list.name}</span>
                        <span className={clsx('text-[10px]', isActive ? 'text-blue-400/70' : 'text-[var(--ink-mute)]')}>
                            {count}
                        </span>
                    </button>
                    {!isActive && list.id !== DEFAULT_LIST_ID && (
                        <div className='flex items-center pr-1'>
                            <button
                                type='button'
                                onClick={(e) => {
                                    e.preventDefault()
                                    e.stopPropagation()
                                    onStartRename()
                                }}
                                className='grid size-6 place-items-center rounded text-[var(--ink-mute)] opacity-0 transition-opacity hover:text-[var(--ink)] focus-visible:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100'
                                aria-label={`Rename ${list.name}`}
                            >
                                <PencilIcon width={10} height={10} />
                            </button>
                            <button
                                type='button'
                                onClick={(e) => {
                                    e.preventDefault()
                                    e.stopPropagation()
                                    onConfirmDelete()
                                }}
                                className='grid size-6 place-items-center rounded text-[var(--ink-mute)] opacity-0 transition-opacity hover:text-red-400 focus-visible:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100'
                                aria-label={`Delete ${list.name}`}
                            >
                                <XIcon width={10} height={10} />
                            </button>
                        </div>
                    )}
                </div>
            )}

            {showDelete && (
                <div className='absolute left-1/2 top-full z-50 mt-1.5 min-w-[140px] -translate-x-1/2 rounded-lg border border-[var(--line)] bg-[var(--paper-3)] p-2 shadow-xl'>
                    <p className='mb-2 px-1 text-[11px] text-[var(--ink)]'>Delete &ldquo;{list.name}&rdquo;?</p>
                    <div className='flex justify-end gap-1.5'>
                        <button
                            type='button'
                            onClick={(e) => {
                                e.preventDefault()
                                e.stopPropagation()
                                onCancelDelete()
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
                                onDelete()
                            }}
                            className='min-h-6 rounded-md bg-red-500/60 px-2 py-0.5 text-[11px] font-medium text-white transition-colors hover:bg-red-500/80'
                        >
                            Delete
                        </button>
                    </div>
                </div>
            )}
        </div>
    )
}
