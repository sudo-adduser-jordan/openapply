'use client'

import type { KeyboardEvent, RefObject } from 'react'
import { isImeComposing } from '@/lib/keyboard'

interface ListNameInputProps {
    value: string
    onChange: (value: string) => void
    onCreate: () => void
    onCancel: () => void
    autoFocus?: boolean
    className?: string
    inputRef?: RefObject<HTMLInputElement | null>
    ariaLabel?: string
}

export function ListNameInput({
    value,
    onChange,
    onCreate,
    onCancel,
    autoFocus,
    className,
    inputRef,
    ariaLabel = 'List name',
}: ListNameInputProps) {
    function handleKeyDown(e: KeyboardEvent) {
        if (e.key === 'Enter') {
            e.preventDefault()
            if (isImeComposing(e)) return
            onCreate()
        }
        if (e.key === 'Escape') {
            onCancel()
        }
    }

    return (
        <input
            ref={inputRef}
            type='text'
            aria-label={ariaLabel}
            value={value}
            onChange={(e) => onChange(e.target.value)}
            onKeyDown={handleKeyDown}
            placeholder='List name…'
            autoFocus={autoFocus}
            className={className}
        />
    )
}
