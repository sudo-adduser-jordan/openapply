import { useState } from 'react'
import { AllJobsList } from '@/components/AllJobsList'
import { computeManifestStats } from '@/utils/client-manifest'
import { JobsGate } from '@/components/DataGate'
import DirectoryLayout from '@/components/DirectoryLayout'

export default function JobsDirectoryPage() {
    const [now] = useState(() => Date.now())
    return (
        <JobsGate>
            {(jobs) => (
                <DirectoryLayout title='Jobs' stats={computeManifestStats(jobs)}>
                    <AllJobsList jobs={jobs} now={now} />
                </DirectoryLayout>
            )}
        </JobsGate>
    )
}
