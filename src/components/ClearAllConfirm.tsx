'use client'

import { useState } from 'react'
import { ConfirmDialog } from '@/components/ConfirmDialog'

interface ClearAllConfirmProps {
    message: string
    onClear: () => void
    confirmLabel?: string
}

export function ClearAllConfirm({ message, onClear, confirmLabel = 'Clear All' }: ClearAllConfirmProps) {
    const [open, setOpen] = useState(false)

    return (
        <div className='relative'>
            <button
                type='button'
                onClick={() => setOpen(true)}
                className='inline-flex min-h-6 items-center text-[11px] font-medium text-red-400/80 transition-colors hover:text-red-400'
            >
                {confirmLabel}
            </button>
            <ConfirmDialog
                open={open}
                onConfirm={() => {
                    onClear()
                    setOpen(false)
                }}
                onCancel={() => setOpen(false)}
                message={message}
                confirmLabel={confirmLabel}
            />
        </div>
    )
}
