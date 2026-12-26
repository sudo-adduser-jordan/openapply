import { CompaniesListClient } from '@/components/CompaniesListClient'
import { computeManifestStats } from '@/utils/client-manifest'
import { JobsGate } from '@/components/DataGate'
import DirectoryLayout from '@/components/DirectoryLayout'

export default function CompaniesDirectoryPage() {
    return (
        <JobsGate>
            {(jobs) => (
                <DirectoryLayout title='Companies' stats={computeManifestStats(jobs)}>
                    <CompaniesListClient jobs={jobs} />
                </DirectoryLayout>
            )}
        </JobsGate>
    )
}
