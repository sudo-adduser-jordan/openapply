import '@testing-library/jest-dom/vitest'

if (typeof HTMLDialogElement !== 'undefined') {
    const proto = HTMLDialogElement.prototype as HTMLDialogElement & {
        showModal?: () => void
        close?: (returnValue?: string) => void
        returnValue?: string
    }
    if (!('returnValue' in proto)) {
        Object.defineProperty(proto, 'returnValue', {
            configurable: true,
            writable: true,
            value: '',
        })
    }
    if (!proto.showModal) {
        proto.showModal = function showModal() {
            if (this.open) return
            this.setAttribute('open', '')
            this.dispatchEvent(new Event('toggle'))
        }
    }
    if (!proto.close) {
        proto.close = function close(returnValue?: string) {
            if (returnValue !== undefined) this.returnValue = returnValue
            this.removeAttribute('open')
            this.dispatchEvent(new Event('close'))
        }
    }
    if (typeof HTMLFormElement !== 'undefined') {
        HTMLFormElement.prototype.requestSubmit = function requestSubmit(submitter?: HTMLElement | null) {
            const event = new Event('submit', { bubbles: true, cancelable: true })
            Object.defineProperty(event, 'submitter', { value: submitter ?? null, configurable: true })
            this.dispatchEvent(event)
        }
    }
    document.addEventListener('submit', (event) => {
        const form = event.target
        if (!(form instanceof HTMLFormElement) || form.method !== 'dialog') return
        const dialog = form.closest('dialog')
        const submitter = (event as SubmitEvent).submitter as HTMLButtonElement | null
        if (dialog) dialog.close(submitter?.value ?? '')
    })
}
