import { describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen } from '@testing-library/react'
import { isImeComposing } from '@/lib/keyboard'
import { ListNameInput } from '@/components/ListNameInput'

describe('isImeComposing', () => {
    it('detects native and React composition state', () => {
        expect(isImeComposing({ isComposing: true })).toBe(true)
        expect(isImeComposing({ keyCode: 229 })).toBe(true)
        expect(isImeComposing({ nativeEvent: { isComposing: true } })).toBe(true)
        expect(isImeComposing({ nativeEvent: { keyCode: 229 } })).toBe(true)
        expect(isImeComposing({ isComposing: false, keyCode: 13 })).toBe(false)
    })

    it('does not submit a list name while an IME is composing', () => {
        const onCreate = vi.fn()
        render(
            <ListNameInput
                value='Engineer'
                onChange={() => undefined}
                onCreate={onCreate}
                onCancel={() => undefined}
            />,
        )
        const input = screen.getByRole('textbox', { name: 'List name' })
        fireEvent.keyDown(input, { key: 'Enter', isComposing: true })
        fireEvent.keyDown(input, { key: 'Enter', keyCode: 229 })
        expect(onCreate).not.toHaveBeenCalled()
        fireEvent.keyDown(input, { key: 'Enter' })
        expect(onCreate).toHaveBeenCalledTimes(1)
    })
})
