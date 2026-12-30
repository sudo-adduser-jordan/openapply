import type { JobMarker, SqliteTableRow, WatchlistCategory, WatchlistCompany } from '@/types'

const PARQUET_BASE = 'https://github.com/sudo-adduser-jordan/openats/raw/refs/heads/main/data/parquet'

const WATCHLIST_FILES = [
    {
        id: '500',
        name: '500',
        description: 'Top 500 companies',
        file: 'watchlists/500.parquet',
    },
    {
        id: '1000',
        name: '1000',
        description: '1000 companies',
        file: 'watchlists/1000.parquet',
    },
    {
        id: '2000',
        name: '2000',
        description: '2000 companies',
        file: 'watchlists/2000.parquet',
    },
]

export type ParquetRow = Record<string, unknown>

let wasmReady: Promise<void> | null = null

async function ensureWasm(): Promise<void> {
    if (!wasmReady) {
        wasmReady = (async () => {
            const [{ default: initWasm }, wasmModule] = await Promise.all([
                import('parquet-wasm/esm'),
                import('parquet-wasm/esm/parquet_wasm_bg.wasm?url'),
            ])
            await initWasm({ module_or_path: wasmModule.default })
        })()
    }
    await wasmReady
}

export function toNullableString(value: unknown): string | null {
    if (value === null || value === undefined) return null
    return String(value)
}

function toStringValue(value: unknown): string {
    return toNullableString(value) ?? ''
}

function toBool(value: unknown): boolean | null {
    if (value === null || value === undefined) return null
    if (typeof value === 'boolean') return value
    if (typeof value === 'bigint') return value !== BigInt(0)
    if (typeof value === 'number') return value !== 0
    if (typeof value === 'string') return value === '1' || value.toLowerCase() === 'true'
    return null
}

function toNum(value: unknown): number | null {
    if (value === null || value === undefined) return null
    if (typeof value === 'number') return value
    if (typeof value === 'bigint') return Number(value)
    if (typeof value === 'string') {
        const parsed = Number(value)
        return Number.isNaN(parsed) ? null : parsed
    }
    return null
}

export function rowsToJobs(rows: ParquetRow[]): JobMarker[] {
    return rows.map((row) => {
        const atsId = toStringValue(row.ats_id)
        const url = toStringValue(row.url)
        return {
            url,
            title: toStringValue(row.title),
            location: toStringValue(row.location),
            company: toStringValue(row.company),
            ats_id: atsId,
            id: atsId || url,
            salary_currency: toNullableString(row.salary_currency),
            salary_period: toNullableString(row.salary_period),
            salary_summary: toNullableString(row.salary_summary),
            experience: toNullableString(row.experience),
            posted_at: toNullableString(row.posted_at),
            fetched_at: toNullableString(row.fetched_at),
            ats_type: toNullableString(row.ats_type),
            global_id: toNullableString(row.global_id),
            is_remote: toBool(row.is_remote),
            salary_min: toNum(row.salary_min),
            salary_max: toNum(row.salary_max),
            department: toNullableString(row.department),
            team: toNullableString(row.team),
            employment_type: toNullableString(row.employment_type),
            requisition_id: toNullableString(row.requisition_id),
            apply_url: toNullableString(row.apply_url),
            commitment: toNullableString(row.commitment),
            country_iso: toNullableString(row.country_iso),
            region: toNullableString(row.region),
            lat: toNum(row.lat),
            lon: toNum(row.lon),
        }
    })
}

export function rowsToWatchlistCompanies(rows: ParquetRow[]): {
    companies: WatchlistCompany[]
    totalJobs: number
} {
    const seen = new Map<string, WatchlistCompany>()
    for (const row of rows) {
        const name = toStringValue(row.name)
        if (!name || seen.has(name)) continue
        const slugSource = toStringValue(row.company_slug) || toStringValue(row.ats_id)
        seen.set(name, {
            name,
            slug: slugSource.split('/')[0] || '',
            ats: toStringValue(row.ats_type) || toStringValue(row.ats),
        })
    }
    return { companies: Array.from(seen.values()), totalJobs: rows.length }
}

export function rowsToWatchlistCategory(rows: ParquetRow[], source: (typeof WATCHLIST_FILES)[number]): WatchlistCategory {
    const { companies, totalJobs } = rowsToWatchlistCompanies(rows)
    return {
        id: source.id,
        name: source.name,
        description: source.description,
        source: source.file,
        companies,
        totalJobs,
    }
}

export function rowsToTableRows(rows: ParquetRow[]): SqliteTableRow[] {
    return rows.map((row) => {
        const result: SqliteTableRow = {}
        for (const [key, value] of Object.entries(row)) {
            result[key] = toNullableString(value)
        }
        return result
    })
}

async function parseParquet(filePath: string): Promise<ParquetRow[]> {
    const response = await fetch(`${PARQUET_BASE}/${filePath}`)
    if (!response.ok) {
        throw new Error(`Failed to fetch parquet: ${response.status} ${response.statusText}`)
    }
    const bytes = new Uint8Array(await response.arrayBuffer())
    await ensureWasm()
    const [{ readParquet }, { tableFromIPC }] = await Promise.all([import('parquet-wasm/esm'), import('apache-arrow')])
    const wasmTable = readParquet(bytes)
    const table = tableFromIPC(wasmTable.intoIPCStream())
    return table.toArray() as ParquetRow[]
}

export async function loadParquetJobs(): Promise<JobMarker[]> {
    const rows = await parseParquet('jobs_recent.parquet')
    return rowsToJobs(rows)
}

export async function loadParquetWatchlists(): Promise<WatchlistCategory[]> {
    return Promise.all(
        WATCHLIST_FILES.map(async (source) => {
            const rows = await parseParquet(source.file)
            return rowsToWatchlistCategory(rows, source)
        }),
    )
}

export async function loadParquetCompanies(): Promise<SqliteTableRow[]> {
    return rowsToTableRows(await parseParquet('companies.parquet'))
}

export function rowsToAtsRows(rows: ParquetRow[]): SqliteTableRow[] {
    const seen = new Set<string>()
    const result: SqliteTableRow[] = []
    for (const row of rows) {
        const ats = toStringValue(row.ats).trim()
        if (!ats || seen.has(ats)) continue
        seen.add(ats)
        result.push({ ats, name: ats, slug: ats, url: '', raw: null })
    }
    return result.sort((a, b) => (a.ats ?? '').localeCompare(b.ats ?? ''))
}

export async function loadParquetAts(): Promise<SqliteTableRow[]> {
    return rowsToAtsRows(await parseParquet('companies.parquet'))
}
