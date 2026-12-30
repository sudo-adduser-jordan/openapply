import { useEffect, useRef } from 'react'

export function useModalDialog(open: boolean) {
    const dialogRef = useRef<HTMLDialogElement>(null)

    useEffect(() => {
        const dialog = dialogRef.current
        if (!dialog) return
        if (open) {
            if (!dialog.open) dialog.showModal()
        } else if (dialog.open) {
            dialog.close()
        }
    }, [open])

    useEffect(() => {
        if (!open) return
        const dialog = dialogRef.current
        if (!dialog) return
        dialog.setAttribute('closedby', 'any')
        if (typeof HTMLDialogElement !== 'undefined' && 'closedBy' in HTMLDialogElement.prototype) {
            return
        }
        const isOutside = (event: PointerEvent) => {
            const rect = dialog.getBoundingClientRect()
            return event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom
        }
        let pressedOutside = false
        const handlePointerDown = (event: PointerEvent) => {
            pressedOutside = isOutside(event)
        }
        const handlePointerUp = (event: PointerEvent) => {
            if (pressedOutside && isOutside(event)) dialog.close()
        }
        dialog.addEventListener('pointerdown', handlePointerDown)
        dialog.addEventListener('pointerup', handlePointerUp)
        return () => {
            dialog.removeEventListener('pointerdown', handlePointerDown)
            dialog.removeEventListener('pointerup', handlePointerUp)
        }
    }, [open])

    return dialogRef
}
