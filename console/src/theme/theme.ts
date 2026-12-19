import { createContext, useContext } from 'react'

/** Storage key shared with public/theme-init.js. */
export const THEME_STORAGE_KEY = 'lgw-theme'

export const THEMES = ['light', 'dark', 'system'] as const
export type Theme = (typeof THEMES)[number]

export function isTheme(value: unknown): value is Theme {
  return (THEMES as readonly unknown[]).includes(value)
}

/** The saved choice: `system` when there is none, or without storage. */
export function savedTheme(): Theme {
  try {
    const saved = localStorage.getItem(THEME_STORAGE_KEY)
    return isTheme(saved) ? saved : 'system'
  } catch {
    return 'system'
  }
}

/**
 * Puts the theme on <html>: the `dark` class, which the semantic palette in index.css
 * switches on, and `color-scheme` for native controls. The same rule as
 * public/theme-init.js, which runs before the first paint.
 */
export function applyTheme(theme: Theme) {
  const dark = theme === 'dark' || (theme === 'system' && window.matchMedia('(prefers-color-scheme: dark)').matches)
  const root = document.documentElement
  root.classList.toggle('dark', dark)
  root.style.colorScheme = dark ? 'dark' : 'light'
}

export interface ThemeContextValue {
  /** What the user chose, not what it resolves to. */
  theme: Theme
  setTheme: (theme: Theme) => void
}

export const ThemeContext = createContext<ThemeContextValue>({ theme: 'system', setTheme: () => {} })

export function useTheme(): ThemeContextValue {
  return useContext(ThemeContext)
}
