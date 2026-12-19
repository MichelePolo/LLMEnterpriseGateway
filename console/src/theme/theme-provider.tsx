import { type ReactNode, useCallback, useEffect, useMemo, useState } from 'react'

import { applyTheme, isTheme, savedTheme, type Theme, THEME_STORAGE_KEY, ThemeContext } from './theme'

/** Applies a theme change without the colors fading from one theme to the other. */
function withoutTransitions(change: () => void) {
  const style = document.createElement('style')
  style.textContent = '*,*::before,*::after{transition:none!important}'
  document.head.appendChild(style)
  change()
  // Reading a computed style makes the change land while transitions are still off.
  void window.getComputedStyle(document.body).opacity
  setTimeout(() => style.remove(), 1)
}

/**
 * Light / dark / system theme, saved in the browser. Ours and not a library, so that the
 * console renders no inline script: its Content-Security-Policy allows scripts only from
 * its own files (ADR-0037). public/theme-init.js applies the saved theme before the
 * first paint.
 */
export function ThemeProvider({ children }: { children: ReactNode }) {
  const [theme, setThemeState] = useState<Theme>(savedTheme)

  const setTheme = useCallback((next: Theme) => {
    try {
      localStorage.setItem(THEME_STORAGE_KEY, next)
    } catch {
      // Without storage the choice lasts as long as the page.
    }
    setThemeState(next)
  }, [])

  useEffect(() => {
    withoutTransitions(() => applyTheme(theme))
    if (theme !== 'system') return
    // Follow the system while the choice is `system`.
    const media = window.matchMedia('(prefers-color-scheme: dark)')
    const follow = () => withoutTransitions(() => applyTheme('system'))
    media.addEventListener('change', follow)
    return () => media.removeEventListener('change', follow)
  }, [theme])

  // Another tab of the console changed the theme.
  useEffect(() => {
    const onStorage = (e: StorageEvent) => {
      if (e.key === THEME_STORAGE_KEY) setThemeState(isTheme(e.newValue) ? e.newValue : 'system')
    }
    window.addEventListener('storage', onStorage)
    return () => window.removeEventListener('storage', onStorage)
  }, [])

  const value = useMemo(() => ({ theme, setTheme }), [theme, setTheme])
  return <ThemeContext value={value}>{children}</ThemeContext>
}
