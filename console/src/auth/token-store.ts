/**
 * Where the console keeps the personal access token (ADR-0021).
 *
 * Default: sessionStorage, so the token disappears when the tab is closed. Only if the
 * user asks to be remembered on this device does it go to localStorage. Nothing else of
 * the session is persisted: identity and permissions are always read again from `/me`.
 */
const KEY = 'lgw-access-token'

type Listener = (token: string | null) => void
const listeners = new Set<Listener>()

function read(): string | null {
  try {
    return sessionStorage.getItem(KEY) ?? localStorage.getItem(KEY)
  } catch {
    return null
  }
}

let current: string | null = read()

export const tokenStore = {
  get(): string | null {
    return current
  },
  set(token: string, remember: boolean) {
    current = token
    try {
      sessionStorage.setItem(KEY, token)
      if (remember) localStorage.setItem(KEY, token)
      else localStorage.removeItem(KEY)
    } catch {
      // Storage unavailable (private mode): the token lives in memory only.
    }
    listeners.forEach((l) => l(token))
  },
  clear() {
    current = null
    try {
      sessionStorage.removeItem(KEY)
      localStorage.removeItem(KEY)
    } catch {
      // nothing to clean
    }
    listeners.forEach((l) => l(null))
  },
  subscribe(listener: Listener): () => void {
    listeners.add(listener)
    return () => listeners.delete(listener)
  },
}

/**
 * Whether the console is signed in with the session cookie of an OIDC login (ADR-0022).
 * The cookie itself is HttpOnly and never visible here: this flag only tells the API
 * client that a 401 without a bearer token means the session ended.
 */
let cookieSession = false
const cookieListeners = new Set<() => void>()

export const cookieSessionState = {
  get(): boolean {
    return cookieSession
  },
  set(active: boolean) {
    cookieSession = active
  },
  /** The control plane refused the cookie: tell the session to read /me again. */
  ended() {
    if (!cookieSession) return
    cookieSession = false
    cookieListeners.forEach((l) => l())
  },
  subscribe(listener: () => void): () => void {
    cookieListeners.add(listener)
    return () => cookieListeners.delete(listener)
  },
}
