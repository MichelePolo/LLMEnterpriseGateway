// Applies the saved theme before the first paint, to avoid a flash of the wrong theme.
// Kept as an external file (not inline) so that a strict Content-Security-Policy works.
// Must match the storage key and values used by ThemeProvider (src/theme/theme-provider.tsx).
;(function () {
  try {
    var saved = localStorage.getItem('lgw-theme') || 'system'
    var dark =
      saved === 'dark' ||
      (saved === 'system' && window.matchMedia('(prefers-color-scheme: dark)').matches)
    var root = document.documentElement
    root.classList.toggle('dark', dark)
    root.style.colorScheme = dark ? 'dark' : 'light'
  } catch (e) {
    /* storage unavailable: CSS defaults apply */
  }
})()
