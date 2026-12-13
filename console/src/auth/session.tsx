import { useQuery, useQueryClient } from '@tanstack/react-query'
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'

import { ApiError, adminApi, bearer, call, type Schemas } from '@/api/client'

import { tokenStore } from './token-store'

export type CurrentUser = Schemas['CurrentUser']

interface Session {
  token: string | null
  me: CurrentUser | undefined
  loading: boolean
  error: unknown
  retry: () => void
  /** Checks the token against `/me`, then keeps it. Throws ApiError when it is refused. */
  login: (token: string, remember: boolean) => Promise<void>
  logout: () => void
}

const SessionContext = createContext<Session | null>(null)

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

  const me = useQuery({
    queryKey: ['me', token],
    enabled: token !== null,
    queryFn: async () => (await call(adminApi.GET('/me'))).data,
    retry: (count, err) => !(err instanceof ApiError && err.status === 401) && count < 2,
  })

  const login = useCallback(
    async (candidate: string, remember: boolean) => {
      const { data } = await call(adminApi.GET('/me', { headers: bearer(candidate) }))
      queryClient.setQueryData(['me', candidate], data)
      tokenStore.set(candidate, remember)
    },
    [queryClient],
  )

  const logout = useCallback(() => tokenStore.clear(), [])

  const value = useMemo<Session>(
    () => ({
      token,
      me: me.data,
      loading: token !== null && me.isPending,
      error: me.error,
      retry: () => void me.refetch(),
      login,
      logout,
    }),
    [token, me, login, logout],
  )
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
