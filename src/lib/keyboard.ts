interface ImeKeyboardEventLike {
    isComposing?: boolean
    keyCode?: number
    nativeEvent?: {
        isComposing?: boolean
        keyCode?: number
    }
}

export function isImeComposing(event: ImeKeyboardEventLike): boolean {
    const native = event.nativeEvent ?? event
    return Boolean(native.isComposing) || native.keyCode === 229 || event.keyCode === 229
}
