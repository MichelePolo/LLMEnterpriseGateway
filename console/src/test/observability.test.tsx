import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { tokenStore } from '@/auth/token-store'
import { ME, mockAdminApi, renderApp } from './helpers'

const first = '1234567890abcdef1234567890abcdef'
const second = 'abcde123abcde123abcde123abcde123'
const request = {
  request_id: 'req_01',
  recorded_at: '2026-12-30T10:00:00Z',
  model: 'local-chat',
  dialect: 'chat_completions',
  status: 'success',
  attempts: [
    { deployment_id: 'dep_1', status: 'error', local: true, trace_id: first },
    { deployment_id: 'dep_2', status: 'success', local: false, trace_id: second },
  ],
}

async function setup(enabled: boolean, row = request) {
  tokenStore.set('test', false)
  const queries: URLSearchParams[] = []
  mockAdminApi({
    'GET /setup': () => ({ body: { required: false } }),
    'GET /me': () => ({ body: ME }),
    'GET /usage/receipts': (r) => {
      const query = new URL(r.url).searchParams
      queries.push(query)
      const data = query.has('request_id') ? [] : [row]
      return { body: { data, next_cursor: null, local_jaeger: enabled } }
    },
  })
  await renderApp('/observability')
  await screen.findByText('req_01', {}, { timeout: 3000 })
  return queries
}

afterEach(() => {
  cleanup()
  tokenStore.clear()
  vi.unstubAllGlobals()
})

describe('observability', () => {
  it('links each attempt of a fallback and searches inside the current organization', async () => {
    const queries = await setup(true)
    const links = screen.getAllByRole('link', { name: /Apri traccia/ })
    expect(links.map((a) => a.getAttribute('href'))).toEqual([first, second].map((id) => 'http://127.0.0.1:26686/trace/' + id))
    expect(links[0].getAttribute('rel')).toContain('noreferrer')
    expect(queries[0].get('organization_id')).toEqual(ME.organizations[0].organization_id)
    fireEvent.change(screen.getByLabelText('ID richiesta'), { target: { value: ' req_missing ' } })
    fireEvent.click(screen.getByRole('button', { name: 'Cerca' }))
    await waitFor(() => expect(queries.at(-1)?.get('request_id')).toBe('req_missing'))
    expect(await screen.findByText('Nessuna richiesta per questi filtri')).toBeTruthy()
  })

  it('keeps historical IDs without links when local tracing is off', async () => {
    await setup(false)
    expect(screen.queryByRole('link', { name: /Jaeger/ })).toBeNull()
    expect(screen.getByText(first)).toBeTruthy()
  })

  it('does not navigate on missing or invalid IDs', async () => {
    await setup(true, { ...request, attempts: ['', '../bad', '0'.repeat(32)].map((trace_id) => ({ ...request.attempts[0], trace_id })) })
    expect(screen.queryByRole('link', { name: /Apri traccia/ })).toBeNull()
    expect(screen.getAllByText('Traccia non registrata')).toHaveLength(3)
  })
})
