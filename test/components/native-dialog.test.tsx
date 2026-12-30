import { describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen } from '@testing-library/react'
import { ConfirmDialog } from '@/components/ConfirmDialog'
import { EMPTY_FILTERS, FilterDialog } from '@/components/FilterDialog'

describe('native dialogs', () => {
    it('uses a modal dialog for destructive confirmations and honors cancel/confirm', () => {
        const onConfirm = vi.fn()
        const onCancel = vi.fn()
        const { rerender } = render(
            <ConfirmDialog open={false} onConfirm={onConfirm} onCancel={onCancel} message='Delete all?' confirmLabel='Delete' />,
        )
        rerender(<ConfirmDialog open onConfirm={onConfirm} onCancel={onCancel} message='Delete all?' confirmLabel='Delete' />)
        const dialog = screen.getByRole('dialog', { name: 'Delete all?' })
        expect(dialog).toHaveAttribute('open')
        expect(screen.getByRole('button', { name: 'Cancel' })).toBeInTheDocument()

        fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
        expect(onCancel).toHaveBeenCalledTimes(1)

        rerender(<ConfirmDialog open={false} onConfirm={onConfirm} onCancel={onCancel} message='Delete all?' confirmLabel='Delete' />)
        rerender(<ConfirmDialog open onConfirm={onConfirm} onCancel={onCancel} message='Delete all?' confirmLabel='Delete' />)
        fireEvent.click(screen.getByRole('button', { name: 'Delete' }))
        expect(onConfirm).toHaveBeenCalledTimes(1)
    })

    it('renders the filter dialog as a native labeled dialog with associated search label', () => {
        const onClose = vi.fn()
        const { rerender } = render(
            <FilterDialog
                isOpen
                onClose={onClose}
                jobs={[]}
                onApplyFilters={vi.fn()}
                current={EMPTY_FILTERS}
                sortBy='recent'
                onSortChange={vi.fn()}
                showSalary={false}
                onShowSalaryChange={vi.fn()}
            />,
        )
        const dialog = screen.getByRole('dialog', { name: 'Filter jobs' })
        expect(dialog).toHaveAttribute('open')
        expect(dialog).not.toHaveAttribute('aria-modal')
        expect(screen.getByLabelText('Search by keyword')).toBeInTheDocument()
        fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
        expect(onClose).toHaveBeenCalledTimes(1)

        rerender(
            <FilterDialog
                isOpen={false}
                onClose={onClose}
                jobs={[]}
                onApplyFilters={vi.fn()}
                current={EMPTY_FILTERS}
                sortBy='recent'
                onSortChange={vi.fn()}
                showSalary={false}
                onShowSalaryChange={vi.fn()}
            />,
        )
        expect(dialog).not.toHaveAttribute('open')
    })
})
