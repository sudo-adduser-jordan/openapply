import { useCallback, useState } from 'react'

const SHOW_SALARY_STORAGE_KEY = 'openapply.showSalary'

function readShowSalary(): boolean {
    if (typeof window === 'undefined') return false
    try {
        return window.localStorage.getItem(SHOW_SALARY_STORAGE_KEY) === 'true'
    } catch {
        return false
    }
}

export function useShowSalary(): [boolean, (showSalary: boolean) => void] {
    const [showSalary, setShowSalaryState] = useState(readShowSalary)

    const setShowSalary = useCallback((next: boolean) => {
        setShowSalaryState(next)
        try {
            window.localStorage.setItem(SHOW_SALARY_STORAGE_KEY, String(next))
        } catch {
            return
        }
    }, [])

    return [showSalary, setShowSalary]
}
