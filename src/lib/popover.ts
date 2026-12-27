export function supportsPopover(): boolean {
    return typeof HTMLElement !== 'undefined' && 'popover' in HTMLElement.prototype
}
