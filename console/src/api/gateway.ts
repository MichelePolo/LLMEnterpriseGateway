import type { ChatFailure, ChatModel } from '@/lib/chat/types'

import type { components } from './inference'

type ModelList = components['schemas']['ModelList']

/**
 * The console's only calls to a node (ADR-0036): the chat's model list and its
 * Messages stream, at `gateway_url`, with the chat token. Everything else goes through
 * the Admin API (`client.ts`).
 */

/** A node call that failed, as the chat shows it. */
export class GatewayError extends Error {
  readonly failure: ChatFailure

  constructor(failure: ChatFailure) {
    super(failure.detail ?? failure.kind)
    this.name = 'GatewayError'
    this.failure = failure
  }
}

const endpoint = (base: string, path: string) => `${base.replace(/\/+$/, '')}${path}`

/** The node's error message, from either dialect's error body. */
async function detailOf(response: Response): Promise<string | undefined> {
  try {
    const body = (await response.json()) as { error?: { message?: unknown } }
    return typeof body.error?.message === 'string' ? body.error.message : undefined
  } catch {
    return undefined
  }
}

/** Turns a failed node response into the failure the page translates. */
export async function failureOf(response: Response): Promise<ChatFailure> {
  const status = response.status
  const detail = await detailOf(response)
  const retry = Number(response.headers.get('retry-after'))
  const retryAfter = Number.isFinite(retry) && retry > 0 ? retry : undefined
  if (status === 401) return { kind: 'unauthorized', status, detail }
  if (status === 403) return { kind: 'forbidden', status, detail }
  // The request itself was refused (a parameter the model does not take, an unknown model).
  if (status === 400 || status === 404 || status === 422) return { kind: 'rejected', status, detail }
  if (status === 413) return { kind: 'too_large', status, detail }
  if (status === 429) return { kind: 'rate_limited', status, detail, retryAfter }
  return { kind: 'provider', status, detail }
}

async function send(input: string, init: RequestInit): Promise<Response> {
  try {
    // Resolved at each call, so tests can replace fetch.
    return await globalThis.fetch(input, init)
  } catch (e) {
    if ((e as Error | undefined)?.name === 'AbortError') throw e
    // A node that is down and a node that refuses the console's origin (CORS) look the same.
    throw new GatewayError({ kind: 'network' })
  }
}

/** Logical models the token may use that can chat, with what they accept. */
export async function listChatModels(gatewayUrl: string, token: string, signal?: AbortSignal): Promise<ChatModel[]> {
  const response = await send(endpoint(gatewayUrl, '/v1/models'), {
    headers: { Authorization: `Bearer ${token}` },
    signal,
  })
  if (!response.ok) throw new GatewayError(await failureOf(response))
  const list = (await response.json()) as ModelList
  return list.data
    .filter((m) => m.gateway?.chat !== false)
    .map((m) => ({
      id: m.id,
      // An older node sends no capabilities: then the chat offers text only.
      vision: m.gateway?.vision ?? false,
      documents: m.gateway?.documents ?? false,
      reasoning: m.gateway?.reasoning ?? false,
      contextWindow: m.gateway?.context_window,
      maxOutputTokens: m.gateway?.max_output_tokens,
    }))
}

/** Starts a streaming Messages call; the caller reads the body with `readSse`. */
export async function streamMessage(gatewayUrl: string, token: string, body: string, signal: AbortSignal): Promise<Response> {
  const response = await send(endpoint(gatewayUrl, '/v1/messages'), {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${token}`,
      'content-type': 'application/json',
      'anthropic-version': '2023-06-01',
    },
    body,
    signal,
  })
  if (!response.ok || !response.body) throw new GatewayError(await failureOf(response))
  return response
}

/** The browser blocks an `http` node from an `https` console (mixed content). */
export function blockedAsMixedContent(gatewayUrl: string, pageProtocol = globalThis.location?.protocol): boolean {
  try {
    return pageProtocol === 'https:' && new URL(gatewayUrl).protocol === 'http:'
  } catch {
    return false
  }
}
