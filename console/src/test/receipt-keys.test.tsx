import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { tokenStore } from '@/auth/token-store'
import { ME, mockAdminApi, problem, renderApp } from './helpers'

const kid = (c: string) => c.repeat(43)
const node = (id: string, name: string, rest: object) => ({
  id,
  version: 1,
  created_at: '2026-12-01T00:00:00Z',
  updated_at: '2026-12-01T00:00:00Z',
  name,
  prefix: 'lgw_node_ab12',
  revoked: false,
  last_seen_at: null,
  applied_snapshot_version: 3,
  reads_credentials: true,
  receipt_key_rotation_requested: false,
  ...rest,
})
const NODES = [
  node('node_1', 'firma', { receipt_key: { kid: kid('A'), registered_at: '2026-12-30T10:00:00Z' } }),
  node('node_2', 'muto', { receipt_key: null }),
  node('node_3', 'chiesta', { receipt_key: null, receipt_key_rotation_requested: true }),
  node('node_4', 'spento', { receipt_key: null, revoked: true }),
]
const key = (c: string, name: string, status: string, rest: object = {}) => ({
  kid: kid(c),
  node_id: 'node_1',
  node_name: name,
  status,
  registered_at: '2026-12-01T10:00:00Z',
  ...rest,
})
const KEYS = [
  key('A', 'firma', 'active'),
  key('B', 'firma', 'retired', { retired_at: '2026-12-30T10:00:00Z' }),
  key('C', 'muto', 'revoked', {
    retired_at: '2026-12-20T10:00:00Z',
    revoked_at: '2026-12-21T10:00:00Z',
    revocation_reason: 'compromised',
  }),
]

async function settings(routes: Parameters<typeof mockAdminApi>[0] = {}) {
  tokenStore.set('test', false)
  const { calls } = mockAdminApi({
    'GET /setup': () => ({ body: { required: false } }),
    'GET /me': () => ({ body: ME }),
    'GET /installation/settings': () => ({ body: { egress_allowlist: [] }, headers: { etag: '"1"' } }),
    'GET /installation/nodes': () => ({ body: { data: NODES, next_cursor: null } }),
    'GET /installation/receipt-keys': () => ({ body: { data: KEYS, next_cursor: null } }),
    ...routes,
  })
  await renderApp('/settings')
  // The names are in both tables: wait for something only the keys have.
  await screen.findByRole('button', { name: 'Copia la chiave AAAAAAAAAAAA…' }, { timeout: 3000 })
  await screen.findByText('Firmate')
  return calls
}

afterEach(() => {
  cleanup()
  tokenStore.clear()
  vi.unstubAllGlobals()
})

describe('receipt keys', () => {
  it('says which nodes sign and asks one of them for a new key', async () => {
    const calls = await settings({ 'POST /installation/nodes/node_2/receipt-key/rotate': () => ({ status: 202 }) })
    expect(screen.getByText('Firmate').closest('tr')?.textContent).toContain('firma')
    expect(screen.getByText('Non firmate').closest('tr')?.textContent).toContain('muto')
    expect(screen.getByText('Chiave nuova chiesta').closest('tr')?.textContent).toContain('chiesta')
    // Not for a revoked node, nor where it was already asked.
    const names = screen.getAllByRole('button', { name: /una chiave nuova per le ricevute/ }).map((b) => b.getAttribute('aria-label'))
    expect(names).toEqual(['Chiedi a firma una chiave nuova per le ricevute', 'Chiedi a muto una chiave nuova per le ricevute'])

    fireEvent.click(screen.getByRole('button', { name: names[1]! }))
    const dialog = await screen.findByRole('alertdialog')
    expect(dialog.textContent).toContain('Le ricevute già firmate restano valide')
    expect(calls.some((c) => c.method === 'POST')).toBe(false)
    fireEvent.click(within(dialog).getByRole('button', { name: 'Chiedi una chiave nuova' }))
    // The list is read again, to show that the new key was asked for.
    await waitFor(() => expect(calls.filter((c) => c.path === '/installation/nodes').length).toBeGreaterThan(1))
    expect(calls.filter((c) => c.method === 'POST').map((c) => c.path)).toEqual(['/installation/nodes/node_2/receipt-key/rotate'])
  })

  it('shows nothing about receipts for a control plane that does not know the keys', async () => {
    tokenStore.set('test', false)
    const { receipt_key: _, ...old } = node('node_1', 'vecchio', {}) as Record<string, unknown>
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      'GET /installation/nodes': () => ({ body: { data: [old], next_cursor: null } }),
      'GET /installation/receipt-keys': () => ({ body: { data: [], next_cursor: null } }),
    })
    await renderApp('/settings')
    expect((await screen.findByText('vecchio')).closest('tr')?.textContent).toContain('—')
    expect(screen.queryByRole('button', { name: /una chiave nuova/ })).toBeNull()
    expect(await screen.findByText(/^Nessuna chiave:/)).toBeTruthy()
  })

  it('revokes a key only after saying what it costs, with a public reason', async () => {
    let refuse = true
    const calls = await settings({
      [`POST /installation/receipt-keys/${kid('A')}/revoke`]: () => (refuse ? problem(403, 'forbidden') : { status: 200, body: KEYS[0] }),
    })
    // The address for whoever verifies is the one of this control plane.
    expect(screen.getByText(`${window.location.origin}/admin/v1/receipt-keys`)).toBeTruthy()
    // A revoked key cannot be revoked again; a retired one can.
    const buttons = screen.getAllByRole('button', { name: /^Revoca la chiave/ })
    expect(buttons.map((b) => b.getAttribute('aria-label'))).toEqual([
      'Revoca la chiave AAAAAAAAAAAA… di firma',
      'Revoca la chiave BBBBBBBBBBBB… di firma',
    ])

    fireEvent.click(buttons[1])
    let dialog = await screen.findByRole('dialog')
    expect(dialog.textContent).toContain('per lui non cambia niente')
    fireEvent.click(within(dialog).getByRole('button', { name: 'Annulla' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

    fireEvent.click(buttons[0])
    dialog = await screen.findByRole('dialog')
    expect(dialog.textContent).toContain('nemmeno quelle vecchie')
    expect(dialog.textContent).toContain('Il nodo smette di firmare')
    expect(within(dialog).getByText(/È pubblico/)).toBeTruthy()
    fireEvent.change(within(dialog).getByLabelText('Motivo'), { target: { value: 'unspecified' } })
    fireEvent.click(within(dialog).getByRole('button', { name: 'Revoca' }))
    // A refusal stays in the dialog.
    expect(await within(dialog).findByRole('alert')).toBeTruthy()
    refuse = false
    fireEvent.click(within(dialog).getByRole('button', { name: 'Revoca' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    expect(calls.filter((c) => c.method === 'POST').map((c) => c.body)).toEqual([{ reason: 'unspecified' }, { reason: 'unspecified' }])
    // Both lists are read again: the node of a revoked key no longer signs.
    await waitFor(() => {
      for (const path of ['/installation/nodes', '/installation/receipt-keys']) {
        expect(calls.filter((c) => c.path === path).length, path).toBeGreaterThan(1)
      }
    })
  })

  it('copies the signed receipt of a request, where there is one', async () => {
    tokenStore.set('test', false)
    const writeText = vi.fn(async () => {})
    vi.stubGlobal('navigator', { ...window.navigator, language: 'it', clipboard: { writeText } })
    const row = (request_id: string, rest: object) => ({
      request_id,
      recorded_at: '2026-12-30T10:00:00Z',
      model: 'local-chat',
      dialect: 'chat_completions',
      status: 'success',
      attempts: [],
      ...rest,
    })
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      'GET /usage/receipts': () => ({
        body: { data: [row('req_signed', { signed_receipt: 'aaa.bbb.ccc' }), row('req_plain', {})], next_cursor: null },
      }),
    })
    await renderApp('/observability')
    await screen.findByText('req_plain', {}, { timeout: 3000 })
    const copy = screen.getAllByRole('button', { name: 'Copia la ricevuta firmata' })
    expect(copy).toHaveLength(1)
    expect(copy[0].closest('article')?.textContent).toContain('req_signed')
    fireEvent.click(copy[0])
    expect(await screen.findByText('Copiato')).toBeTruthy()
    expect(writeText).toHaveBeenCalledWith('aaa.bbb.ccc')
  })
})
