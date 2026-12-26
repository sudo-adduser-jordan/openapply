import { describe, it, expect, beforeEach } from 'vitest'
import { render, screen, fireEvent } from '@testing-library/react'
import { ThemeToggle } from '@/components/ThemeToggle'

const localStorageMock = (() => {
    let store: Record<string, string> = {}
    return {
        getItem: (key: string) => store[key] ?? null,
        setItem: (key: string, value: string) => {
            store[key] = value
        },
        removeItem: (key: string) => {
            delete store[key]
        },
        clear: () => {
            store = {}
        },
    }
})()

Object.defineProperty(window, 'localStorage', { value: localStorageMock })

beforeEach(() => {
    localStorageMock.clear()
    document.documentElement.removeAttribute('data-theme')
})

describe('ThemeToggle', () => {
    it('renders one icon button for the current theme', () => {
        const { container } = render(<ThemeToggle />)
        expect(screen.getByRole('button', { name: 'Switch to light theme' })).toBeInTheDocument()
        expect(container.querySelectorAll('svg')).toHaveLength(1)
    })

    it('switches to light theme and persists it', () => {
        const { container } = render(<ThemeToggle />)
        fireEvent.click(screen.getByRole('button', { name: 'Switch to light theme' }))
        expect(document.documentElement.getAttribute('data-theme')).toBe('light')
        expect(localStorage.getItem('theme')).toBe('light')
        expect(screen.getByRole('button', { name: 'Switch to dark theme' })).toBeInTheDocument()
        expect(container.querySelectorAll('svg')).toHaveLength(1)
    })

    it('switches back to dark theme', () => {
        render(<ThemeToggle />)
        fireEvent.click(screen.getByRole('button', { name: 'Switch to light theme' }))
        fireEvent.click(screen.getByRole('button', { name: 'Switch to dark theme' }))
        expect(document.documentElement.getAttribute('data-theme')).toBe('dark')
        expect(localStorage.getItem('theme')).toBe('dark')
    })
})
