import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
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

let colorSchemeMeta: HTMLMetaElement

beforeEach(() => {
    Object.defineProperty(window, 'matchMedia', {
        configurable: true,
        value: vi.fn((query: string) => ({
            matches: false,
            media: query,
            onchange: null,
            addEventListener: vi.fn(),
            removeEventListener: vi.fn(),
            addListener: vi.fn(),
            removeListener: vi.fn(),
            dispatchEvent: vi.fn(),
        })),
    })
    localStorageMock.clear()
    document.documentElement.removeAttribute('data-theme')
    colorSchemeMeta = document.createElement('meta')
    colorSchemeMeta.name = 'color-scheme'
    colorSchemeMeta.content = 'light dark'
    document.head.appendChild(colorSchemeMeta)
})

afterEach(() => {
    colorSchemeMeta.remove()
})

describe('ThemeToggle', () => {
    it('renders one icon button for the current theme', () => {
        const { container } = render(<ThemeToggle />)
        expect(screen.getByRole('button', { name: 'Switch to light theme' })).toBeInTheDocument()
        expect(container.querySelectorAll('svg')).toHaveLength(1)
    })

    it('switches to light theme, persists it, and updates color-scheme', () => {
        const { container } = render(<ThemeToggle />)
        fireEvent.click(screen.getByRole('button', { name: 'Switch to light theme' }))
        expect(document.documentElement.getAttribute('data-theme')).toBe('light')
        expect(localStorage.getItem('theme')).toBe('light')
        expect(colorSchemeMeta.content).toBe('light')
        expect(screen.getByRole('button', { name: 'Switch to dark theme' })).toBeInTheDocument()
        expect(container.querySelectorAll('svg')).toHaveLength(1)
    })

    it('returns to the system preference when toggling back to it', () => {
        render(<ThemeToggle />)
        fireEvent.click(screen.getByRole('button', { name: 'Switch to light theme' }))
        fireEvent.click(screen.getByRole('button', { name: 'Switch to dark theme' }))
        expect(document.documentElement.getAttribute('data-theme')).toBe('dark')
        expect(localStorage.getItem('theme')).toBeNull()
        expect(colorSchemeMeta.content).toBe('light dark')
    })

    it('syncs theme changes from another tab', () => {
        render(<ThemeToggle />)
        localStorageMock.setItem('theme', 'light')
        fireEvent(window, new StorageEvent('storage', { key: 'theme', newValue: 'light' }))
        expect(document.documentElement.getAttribute('data-theme')).toBe('light')
        expect(colorSchemeMeta.content).toBe('light')
        expect(screen.getByRole('button', { name: 'Switch to dark theme' })).toBeInTheDocument()
    })
})
