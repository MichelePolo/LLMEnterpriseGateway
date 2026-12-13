import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'

import { ApiError, adminApi, bearer, call, type Schemas } from '@/api/client'

import { cookieSessionState, tokenStore } from './token-store'

export type CurrentUser = Schemas['CurrentUser']

interface Session {
  /** Personal access token kept by the console, if the user signed in with one. */
  token: string | null
  me: CurrentUser | undefined
  /** A user is signed in, with a token or with the session cookie of an OIDC login. */
  signedIn: boolean
  loading: boolean
  error: unknown
  retry: () => void
  /** Checks the token against `/me`, then keeps it. Throws ApiError when it is refused. */
  login: (token: string, remember: boolean) => Promise<void>
  logout: () => Promise<void>
}

const SessionContext = createContext<Session | null>(null)

/**
 * Drops what was read with the ended cookie session. `/me` is reset rather than removed, so
 * that its observer reads it again, gets a 401 and the guard sends the user to the login page.
 */
async function forgetCookieSession(queryClient: QueryClient) {
  queryClient.removeQueries({ predicate: (q) => q.queryKey[0] !== 'me' })
  await queryClient.resetQueries({ queryKey: ['me'] })
}

const unauthorized = (err: unknown) => err instanceof ApiError && err.status === 401

/**
 * Who is using the console. With a stored personal access token (ADR-0021) `/me` is read
 * with it; without one, `/me` is read with the session cookie that an OIDC login leaves
 * (ADR-0022). A 401 simply means nobody is signed in.
 */
export function SessionProvider({ children }: { children: ReactNode }) {
  const queryClient = useQueryClient()
  const [token, setToken] = useState(tokenStore.get())

  useEffect(
    () =>
      tokenStore.subscribe((t) => {
        setToken(t)
        if (!t) queryClient.clear()
      }),
    [queryClient],
  )
  useEffect(
    () =>
      cookieSessionState.subscribe(() => void forgetCookieSession(queryClient)),
    [queryClient],
  )

  const me = useQuery({
    queryKey: ['me', token ?? 'cookie'],
    queryFn: async () => {
      const { data } = await call(adminApi.GET('/me'))
      cookieSessionState.set(data.authentication?.type === 'session')
      return data
    },
    retry: (count, err) => !unauthorized(err) && count < 2,
  })

  const login = useCallback(
    async (candidate: string, remember: boolean) => {
      const { data } = await call(adminApi.GET('/me', { headers: bearer(candidate) }))
      queryClient.setQueryData(['me', candidate], data)
      tokenStore.set(candidate, remember)
    },
    [queryClient],
  )

  const logout = useCallback(async () => {
    if (token) {
      tokenStore.clear()
      return
    }
    try {
      await call(adminApi.POST('/auth/logout'))
    } catch {
      // The session may already be gone; the cookie is cleared either way.
    }
    cookieSessionState.set(false)
    await forgetCookieSession(queryClient)
  }, [token, queryClient])

  const value = useMemo<Session>(() => {
    const signedOut = unauthorized(me.error)
    return {
      token,
      me: signedOut ? undefined : me.data,
      signedIn: !signedOut && me.data !== undefined,
      loading: me.isPending,
      error: signedOut ? null : me.error,
      retry: () => void me.refetch(),
      login,
      logout,
    }
  }, [token, me, login, logout])
  return <SessionContext value={value}>{children}</SessionContext>
}

// oxlint-disable-next-line react/only-export-components
export function useSession(): Session {
  const s = useContext(SessionContext)
  if (!s) throw new Error('useSession outside SessionProvider')
  return s
}

/** The signed-in user; only for pages rendered behind the session guard. */
// oxlint-disable-next-line react/only-export-components
export function useMe(): CurrentUser {
  const { me } = useSession()
  if (!me) throw new Error('useMe without a signed-in user')
  return me
}
