import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { act, cleanup, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'

import { THEME_STORAGE_KEY, useTheme } from '@/theme/theme'
import { ThemeProvider } from '@/theme/theme-provider'

const root = resolve(import.meta.dirname, '../..')

function Probe() {
  const { theme, setTheme } = useTheme()
  return (
    <button type="button" onClick={() => setTheme(theme === 'dark' ? 'light' : 'dark')}>
      {theme}
    </button>
  )
}

afterEach(() => {
  cleanup()
  localStorage.clear()
  document.documentElement.className = ''
})

describe('theme', () => {
  it('applies and saves the choice, without an inline script', () => {
    render(
      <ThemeProvider>
        <Probe />
      </ThemeProvider>,
    )
    const html = document.documentElement
    expect(screen.getByRole('button').textContent).toBe('system')
    expect(html.classList.contains('dark')).toBe(false)

    act(() => screen.getByRole('button').click())
    expect(screen.getByRole('button').textContent).toBe('dark')
    expect(html.classList.contains('dark')).toBe(true)
    expect(html.style.colorScheme).toBe('dark')
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('dark')

    act(() => screen.getByRole('button').click())
    expect(html.classList.contains('dark')).toBe(false)
    expect(html.style.colorScheme).toBe('light')
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light')

    // The Content-Security-Policy of the console refuses inline scripts (ADR-0037).
    expect(document.querySelectorAll('script')).toHaveLength(0)
  })

  it('starts from the saved choice and follows another tab', () => {
    localStorage.setItem(THEME_STORAGE_KEY, 'dark')
    render(
      <ThemeProvider>
        <Probe />
      </ThemeProvider>,
    )
    expect(screen.getByRole('button').textContent).toBe('dark')
    expect(document.documentElement.classList.contains('dark')).toBe(true)

    act(() => {
      window.dispatchEvent(new StorageEvent('storage', { key: THEME_STORAGE_KEY, newValue: 'light' }))
    })
    expect(screen.getByRole('button').textContent).toBe('light')
    expect(document.documentElement.classList.contains('dark')).toBe(false)
    // A value that is not a theme counts as none.
    act(() => {
      window.dispatchEvent(new StorageEvent('storage', { key: THEME_STORAGE_KEY, newValue: 'sepia' }))
    })
    expect(screen.getByRole('button').textContent).toBe('system')
  })
})

describe('index.html', () => {
  const page = new DOMParser().parseFromString(readFileSync(resolve(root, 'index.html'), 'utf8'), 'text/html')

  it('loads every script from a file of the console', () => {
    const scripts = Array.from(page.querySelectorAll('script'))
    expect(scripts.length).toBeGreaterThanOrEqual(2)
    for (const script of scripts) {
      expect(script.getAttribute('src')).toMatch(/^\//)
      expect(script.textContent.trim()).toBe('')
    }
    for (const el of Array.from(page.querySelectorAll('*'))) {
      for (const attr of Array.from(el.attributes)) {
        expect(attr.name.startsWith('on'), `${el.tagName} ${attr.name}`).toBe(false)
        expect(attr.value.trim().toLowerCase().startsWith('javascript:'), `${el.tagName} ${attr.name}`).toBe(false)
      }
    }
    expect(page.querySelectorAll('style')).toHaveLength(0)
  })

  it('applies the theme first, with the key the provider saves', () => {
    expect(page.querySelector('head script')?.getAttribute('src')).toBe('/theme-init.js')
    const init = readFileSync(resolve(root, 'public/theme-init.js'), 'utf8')
    expect(init).toContain(`localStorage.getItem('${THEME_STORAGE_KEY}')`)
  })
})
