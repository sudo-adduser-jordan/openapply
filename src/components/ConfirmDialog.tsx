'use client'

import { useEffect, useId, useRef } from 'react'

interface ConfirmDialogProps {
    open: boolean
    onConfirm: () => void
    onCancel: () => void
    message?: string
    confirmLabel?: string
}

export function ConfirmDialog({
    open,
    onConfirm,
    onCancel,
    message = 'Are you sure?',
    confirmLabel = 'Clear',
}: ConfirmDialogProps) {
    const dialogRef = useRef<HTMLDialogElement>(null)
    const titleId = useId()

    useEffect(() => {
        const dialog = dialogRef.current
        if (!dialog) return
        if (open) {
            if (!dialog.open) dialog.showModal()
        } else if (dialog.open) {
            dialog.close()
        }
    }, [open])

    const handleClose = () => {
        const dialog = dialogRef.current
        if (!dialog) return
        const returnValue = dialog.returnValue
        dialog.returnValue = ''
        if (!open) return
        if (returnValue === 'confirm') onConfirm()
        else onCancel()
    }

    return (
        <dialog
            ref={dialogRef}
            closedby='closerequest'
            aria-labelledby={titleId}
            onClose={handleClose}
            className='app-dialog w-[calc(100%-2.5rem)] max-w-sm rounded-2xl border-0 bg-[var(--paper-2)] p-5 text-[var(--ink)] shadow-[0_24px_64px_rgba(0,0,0,0.6)]'
        >
            <h1 id={titleId} className='m-0 text-[14px] font-medium leading-snug'>
                {message}
            </h1>
            <form method='dialog' className='mt-4 flex justify-end gap-2'>
                <button
                    type='submit'
                    value='cancel'
                    autoFocus
                    className='min-h-6 rounded-md px-2.5 py-1 text-[12px] text-[var(--ink-mute)] transition-colors hover:text-[var(--ink)]'
                >
                    Cancel
                </button>
                <button
                    type='submit'
                    value='confirm'
                    className='min-h-6 rounded-md bg-red-500/60 px-2.5 py-1 text-[12px] font-medium text-white transition-colors hover:bg-red-500/80'
                >
                    {confirmLabel}
                </button>
            </form>
        </dialog>
    )
}
