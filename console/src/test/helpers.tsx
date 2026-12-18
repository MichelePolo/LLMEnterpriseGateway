import { QueryClientProvider } from '@tanstack/react-query'
import { render } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { vi } from 'vitest'

import { makeQueryClient } from '@/api/query-client'
import { SessionProvider } from '@/auth/session'
import { TooltipProvider } from '@/components/ui/tooltip'
import i18n from '@/i18n'
import { AppRoutes } from '@/App'

/** `raw` answers with that text as is (a node's event stream), instead of `body` as JSON. */
type Handler = (req: Request, body: unknown) => { status?: number; body?: unknown; raw?: string; headers?: Record<string, string> }

/** Answers every test gets unless it sets its own: no identity provider on the login page. */
const DEFAULT_ROUTES: Record<string, Handler> = {
  'GET /auth/identity-providers': () => ({ body: { data: [] } }),
}

/**
 * A fake Admin API: routes are "METHOD /path" (path after /admin/v1; a node's paths, like
 * /v1/messages, keep theirs). Every call is
 * recorded with its Authorization header, so tests can check which token was used.
 */
export function mockAdminApi(routes: Record<string, Handler>) {
  const calls: { method: string; path: string; auth: string | null; csrf: string | null; body: unknown }[] = []
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const req = input instanceof Request ? input : new Request(input, init)
    const url = new URL(req.url)
    const path = url.pathname.replace(/^\/admin\/v1/, '')
    const text = req.method === 'GET' || req.method === 'DELETE' ? '' : await req.text()
    const body = text ? JSON.parse(text) : undefined
    calls.push({ method: req.method, path, auth: req.headers.get('Authorization'), csrf: req.headers.get('x-gateway-csrf'), body })
    const handler = routes[`${req.method} ${path}`] ?? DEFAULT_ROUTES[`${req.method} ${path}`]
    if (!handler) {
      return new Response(JSON.stringify({ type: 'about:blank', title: 'Not Found', status: 404, code: 'not_found' }), {
        status: 404,
        headers: { 'Content-Type': 'application/problem+json' },
      })
    }
    const res = handler(req, body)
    const status = res.status ?? 200
    return new Response(status === 204 ? null : (res.raw ?? JSON.stringify(res.body ?? {})), {
      status,
      headers: {
        'Content-Type': status >= 400 ? 'application/problem+json' : 'application/json',
        ...res.headers,
      },
    })
  })
  vi.stubGlobal('fetch', fetchMock)
  return { calls }
}

export function problem(status: number, code: string, detail = code) {
  return { status, body: { type: 'about:blank', title: code, status, code, detail } }
}

/** Renders the whole console at a path, in Italian, with a fresh cache. */
export async function renderApp(path: string) {
  await i18n.changeLanguage('it')
  return render(
    <QueryClientProvider client={makeQueryClient()}>
      <TooltipProvider>
        <MemoryRouter initialEntries={[path]}>
          <SessionProvider>
            <AppRoutes />
          </SessionProvider>
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>,
  )
}

export const ME = {
  id: 'usr_0000000001',
  email: 'admin@example.com',
  display_name: 'Admin',
  installation_admin: true,
  authentication: {
    type: 'access_token',
    credential_id: 'tok_0000000001',
    expires_at: '2027-03-13T08:00:00Z',
    organization_id: null,
  },
  organizations: [
    {
      organization_id: 'org_0000000001',
      name: 'default',
      roles: ['org_admin'],
      payload_reader: false,
      projects: [{ project_id: 'prj_0000000001', name: 'default', role: 'project_admin' }],
    },
  ],
}

/** The same user signed in through OIDC: the console holds no token, only the cookie. */
export const ME_SESSION = {
  ...ME,
  authentication: {
    type: 'session',
    credential_id: 'ses_0000000001',
    expires_at: '2026-12-13T20:00:00Z',
    organization_id: 'org_0000000001',
  },
}

/** Answers /me only to the given bearer token: requests with the cookie get 401. */
export function meFor(token: string, body: unknown = ME) {
  return (req: Request) =>
    req.headers.get('Authorization') === `Bearer ${token}` ? { body } : problem(401, 'unauthorized')
}
