import createClient, { type Middleware } from 'openapi-fetch'

import { cookieSessionState, tokenStore } from '@/auth/token-store'

import type { components, paths } from './admin'

export type Schemas = components['schemas']
export type Problem = Schemas['Problem']

/** Requests that bring their own credential (setup, login check) skip the stored token. */
const OWN_CREDENTIAL = 'x-lgw-own-credential'

/** Writes authenticated by the session cookie must carry it (ADR-0022, CSRF). */
const CSRF_HEADER = 'x-gateway-csrf'

const auth: Middleware = {
  onRequest({ request }) {
    if (request.method !== 'GET' && request.method !== 'HEAD') request.headers.set(CSRF_HEADER, '1')
    if (request.headers.has(OWN_CREDENTIAL)) {
      request.headers.delete(OWN_CREDENTIAL)
      return request
    }
    const token = tokenStore.get()
    if (token && !request.headers.has('Authorization')) {
      request.headers.set('Authorization', `Bearer ${token}`)
    }
    return request
  },
  onResponse({ request, response }) {
    // An expired or revoked token or session ends the session; the login page takes over.
    if (response.status === 401) {
      const sent = request.headers.get('Authorization')
      if (tokenStore.get() && sent === `Bearer ${tokenStore.get()}`) tokenStore.clear()
      else if (!sent) cookieSessionState.ended()
    }
    return response
  },
}

/**
 * Typed client of the Admin API, generated from spec/openapi/admin.yaml
 * (`npm run gen:api`). The console never changes state any other way (ADR-0006).
 */
export const adminApi = createClient<paths>({
  baseUrl: `${globalThis.location?.origin ?? ''}/admin/v1`,
  // Resolved at each call, not at import, so tests can replace fetch.
  fetch: (request) => globalThis.fetch(request),
})
adminApi.use(auth)

/** Headers for a call authenticated with a token that is not (yet) the stored one. */
export function bearer(token: string): Record<string, string> {
  return { Authorization: `Bearer ${token}`, [OWN_CREDENTIAL]: '1' }
}

/** An Admin API failure, with its Problem Details (RFC 9457). */
export class ApiError extends Error {
  readonly status: number
  readonly problem: Problem

  constructor(status: number, problem: Problem) {
    super(problem.detail ?? problem.title)
    this.name = 'ApiError'
    this.status = status
    this.problem = problem
  }

  get code(): string {
    return this.problem.code
  }

  /** Message of the field error at a JSON Pointer of the request body, if any. */
  field(pointer: string): string | undefined {
    return this.problem.errors?.find((e) => e.pointer === pointer)?.message
  }
}

function toProblem(status: number, error: unknown): Problem {
  if (error && typeof error === 'object' && 'code' in error) return error as Problem
  return { type: 'about:blank', title: `HTTP ${status}`, status, code: status === 0 ? 'network_error' : 'unexpected_response' }
}

/**
 * Unwraps an openapi-fetch result: returns data and response, throws ApiError otherwise.
 * Network failures become ApiError with status 0.
 */
export async function call<D>(
  request: Promise<{ data?: D; error?: unknown; response: Response }>,
): Promise<{ data: D; response: Response }> {
  let result: { data?: D; error?: unknown; response: Response }
  try {
    result = await request
  } catch {
    throw new ApiError(0, toProblem(0, null))
  }
  if (!result.response.ok) throw new ApiError(result.response.status, toProblem(result.response.status, result.error))
  return { data: result.data as D, response: result.response }
}

/** ETag of a resource response, for the If-Match of the next write. */
export function etagOf(response: Response): string {
  return response.headers.get('ETag') ?? '*'
}

/**
 * The reason of a change as `x-gateway-change-reason`. A header holds bytes, and `fetch`
 * takes one character per byte: the text goes as its UTF-8 bytes.
 */
export function reasonHeader(reason: string): { 'x-gateway-change-reason'?: string } {
  const text = reason.trim()
  if (!text) return {}
  return { 'x-gateway-change-reason': String.fromCharCode(...new TextEncoder().encode(text)) }
}

/** Configuration version created by a write (`x-gateway-config-version`). */
export function configVersionOf(response: Response): number | null {
  const v = response.headers.get('x-gateway-config-version')
  return v === null ? null : Number(v)
}

/** A fresh Idempotency-Key for a creation; keep it for the retries of the same form. */
export function idempotencyKey(): string {
  return crypto.randomUUID()
}

/** Reads every page of a cursor-paginated list (bounded, the console lists are small). */
export async function fetchAll<T>(
  page: (cursor: string | undefined) => Promise<{ data: { data: T[]; next_cursor?: string | null } }>,
  maxPages = 20,
): Promise<T[]> {
  const items: T[] = []
  let cursor: string | undefined
  for (let i = 0; i < maxPages; i++) {
    const { data } = await page(cursor)
    items.push(...data.data)
    if (!data.next_cursor) break
    cursor = data.next_cursor
  }
  return items
}
