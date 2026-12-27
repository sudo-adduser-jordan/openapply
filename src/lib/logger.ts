import { invoke } from '@tauri-apps/api/core'

type LogOutcome = 'success' | 'error'

function errorFields(error: unknown): Record<string, unknown> {
    if (error instanceof Error) {
        return { error_type: error.name, error_message: error.message }
    }
    if (typeof error === 'string') {
        return { error_message: error }
    }
    return { error_message: String(error) }
}

function isTauriRuntime(): boolean {
    return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

function fallback(event: string, outcome: LogOutcome, fields: Record<string, unknown>): void {
    const line = JSON.stringify({
        timestamp: new Date().toISOString(),
        event,
        outcome,
        level: outcome === 'error' ? 'error' : 'info',
        ...fields,
    })
    if (outcome === 'error') {
        console.error(line)
    } else {
        console.info(line)
    }
}

function emit(event: string, outcome: LogOutcome, fields: Record<string, unknown>): void {
    const payload = { ...fields, source: 'frontend' }
    if (!isTauriRuntime()) {
        fallback(event, outcome, payload)
        return
    }
    void invoke('log_frontend_event', { event, outcome, fields: payload }).catch((error: unknown) => {
        fallback(event, outcome, { ...payload, log_transport_error: errorFields(error) })
    })
}

export function logError(event: string, error: unknown, fields: Record<string, unknown> = {}): void {
    emit(event, 'error', { ...errorFields(error), ...fields })
}

export function logInfo(event: string, fields: Record<string, unknown> = {}): void {
    emit(event, 'success', fields)
}
