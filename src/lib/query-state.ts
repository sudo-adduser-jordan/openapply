import { useCallback, useMemo } from 'react'
import { useSearchParams } from 'react-router'

interface ValueParser<T> {
    parseRaw(raw: string): T | null
    serialize(value: T): string | null
}

export interface QueryParser<T> {
    defaultValue: T
    parse(raw: string | null): T
    serialize(value: T): string | null
    withDefault<D>(defaultValue: D): QueryParser<T | D>
}

function withDefault<T, D>(base: ValueParser<T>, defaultValue: D): QueryParser<T | D> {
    return {
        defaultValue,
        parse(raw) {
            if (raw === null || raw === '') return defaultValue
            const parsed = base.parseRaw(raw)
            return parsed ?? defaultValue
        },
        serialize(value) {
            if (value === null || value === undefined) return null
            return base.serialize(value as T)
        },
        withDefault<ND>(nextDefault: ND) {
            return withDefault(base, nextDefault)
        },
    }
}

const stringBase: ValueParser<string> = {
    parseRaw: (raw) => raw,
    serialize: (value) => (value === '' ? null : value),
}

const integerBase: ValueParser<number> = {
    parseRaw: (raw) => {
        const value = Number(raw)
        return Number.isFinite(value) ? Math.trunc(value) : null
    },
    serialize: (value) => String(value),
}

const booleanBase: ValueParser<boolean> = {
    parseRaw: (raw) => (raw === 'true' ? true : raw === 'false' ? false : null),
    serialize: (value) => (value ? 'true' : 'false'),
}

export const parseAsString = withDefault<string, string | null>(stringBase, null)
export const parseAsInteger = withDefault<number, number | null>(integerBase, null)
export const parseAsBoolean = withDefault<boolean, boolean>(booleanBase, false)

export function parseAsArrayOf<T>(itemParser: QueryParser<T>): QueryParser<NonNullable<T>[]> {
    const base: ValueParser<NonNullable<T>[]> = {
        parseRaw(raw) {
            const parts = raw.split(',').filter(Boolean)
            const values: NonNullable<T>[] = []
            for (const part of parts) {
                const value = itemParser.parse(part)
                if (value !== null && value !== undefined) values.push(value as NonNullable<T>)
            }
            return values
        },
        serialize: (values) => {
            const parts = values.map((value) => itemParser.serialize(value as T)).filter((value): value is string => value !== null)
            return parts.length > 0 ? parts.join(',') : null
        },
    }
    return withDefault<NonNullable<T>[], NonNullable<T>[]>(base, [])
}

interface StringQueryOptions {
    defaultValue?: string
    clearOnDefault?: boolean
}

type SetQueryState<T> = (value: T | ((previous: T) => T) | null) => void

function isParser(config: unknown): config is QueryParser<unknown> {
    return Boolean(config && typeof config === 'object' && 'parse' in config && 'serialize' in config)
}

function valuesEqual<T>(a: T, b: T): boolean {
    if (Array.isArray(a) && Array.isArray(b)) {
        return a.length === b.length && a.every((value, index) => value === b[index])
    }
    return a === b
}

function writeQueryValue<T>(params: URLSearchParams, key: string, parser: QueryParser<T>, clearOnDefault: boolean, resolved: T) {
    if (resolved === null || resolved === undefined) {
        params.delete(key)
        return
    }
    const serialized = parser.serialize(resolved)
    const defaultValueSerialized = parser.serialize(parser.defaultValue)
    if (serialized === null || (clearOnDefault && (valuesEqual(resolved, parser.defaultValue) || serialized === defaultValueSerialized))) {
        params.delete(key)
    } else {
        params.set(key, serialized)
    }
}

export interface QueryUpdate {
    apply(params: URLSearchParams): void
}

export function queryUpdate<T>(
    key: string,
    parser: QueryParser<T>,
    value: T | null,
    options: { clearOnDefault?: boolean } = {},
): QueryUpdate {
    const clearOnDefault = options.clearOnDefault ?? true
    return {
        apply(params) {
            writeQueryValue(params, key, parser, clearOnDefault, value as T)
        },
    }
}

export function useQueryStateBatch(): (updates: QueryUpdate[]) => void {
    const [, setSearchParams] = useSearchParams()
    return useCallback(
        (updates) => {
            setSearchParams(
                (previousParams) => {
                    const params = new URLSearchParams(previousParams)
                    for (const update of updates) update.apply(params)
                    return params
                },
                { replace: true },
            )
        },
        [setSearchParams],
    )
}

export function useQueryState(key: string): [string, SetQueryState<string>]
export function useQueryState(key: string, options: StringQueryOptions): [string, SetQueryState<string>]
export function useQueryState<T>(key: string, parser: QueryParser<T>): [T, SetQueryState<T>]
export function useQueryState<T>(
    key: string,
    config?: QueryParser<T> | StringQueryOptions | { defaultValue?: T; clearOnDefault?: boolean },
): [T | string, SetQueryState<T | string>] {
    const [searchParams, setSearchParams] = useSearchParams()
    const customParser = isParser(config) ? (config as QueryParser<T | string>) : null
    const stringDefault =
        !customParser && config && 'defaultValue' in config
            ? ((config.defaultValue as T | string | undefined) ?? ('' as T | string))
            : ('' as T | string)
    const parser = useMemo<QueryParser<T | string>>(
        () => customParser ?? withDefault<T | string, T | string>(stringBase as unknown as ValueParser<T | string>, stringDefault),
        [customParser, stringDefault],
    )
    const clearOnDefault = !config || !('clearOnDefault' in config) || config.clearOnDefault !== false
    const rawValue = searchParams.get(key)
    const value = useMemo(() => parser.parse(rawValue), [parser, rawValue])

    const setValue = useCallback<SetQueryState<T | string>>(
        (next) => {
            setSearchParams(
                (previousParams) => {
                    const params = new URLSearchParams(previousParams)
                    const current = parser.parse(params.get(key))
                    const resolved = typeof next === 'function' ? (next as (previous: T | string) => T | string)(current) : next
                    writeQueryValue(params, key, parser, clearOnDefault, resolved)
                    return params
                },
                { replace: true },
            )
        },
        [clearOnDefault, key, parser, setSearchParams],
    )

    return [value, setValue]
}
