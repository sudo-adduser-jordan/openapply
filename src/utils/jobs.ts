import type { JobMarker } from '@/types'
import { matchesLocationFilter } from '@/utils/job-filters'

export interface JobFilters {
    company?: string
    atsType?: string
    search?: string
    location?: string
    isRemote?: boolean
    department?: string
    team?: string
    page?: number
    limit?: number
}

export const JOB_LIMIT = 50000

export function selectRecentJobs(jobs: JobMarker[], now = Date.now(), limit = JOB_LIMIT): JobMarker[] {
    return jobs
        .filter((job) => {
            if (!job.posted_at) return false
            const postedAt = Date.parse(job.posted_at)
            return !Number.isNaN(postedAt) && postedAt <= now
        })
        .slice(0, limit)
}

export function filterJobs(jobs: JobMarker[], filters: JobFilters = {}): { jobs: JobMarker[]; total: number } {
    const { company, atsType, search, location, isRemote, department, team, page = 1, limit = JOB_LIMIT } = filters
    const offset = (page - 1) * limit
    let filtered = jobs

    if (company) filtered = filtered.filter((job) => job.company === company)
    if (atsType) filtered = filtered.filter((job) => job.ats_type === atsType)
    if (search) {
        const query = search.toLowerCase()
        filtered = filtered.filter((job) => job.title.toLowerCase().includes(query))
    }
    if (location) filtered = filtered.filter((job) => matchesLocationFilter(job, location))
    if (isRemote !== undefined) {
        filtered = filtered.filter((job) => job.is_remote === isRemote || (isRemote && job.location === 'Remote'))
    }
    if (department) filtered = filtered.filter((job) => job.department === department)
    if (team) filtered = filtered.filter((job) => job.team === team)

    return { jobs: filtered.slice(offset, offset + limit), total: filtered.length }
}
