import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { tokenStore } from '@/auth/token-store'

import { ME, mockAdminApi, problem, renderApp } from './helpers'

const ORG = '/organizations/org_0000000001'
const SERVER = `${ORG}/mcp-servers/mcp_0000000001`

const server = {
  id: 'mcp_0000000001',
  created_at: '2026-12-31T08:00:00Z',
  updated_at: '2026-12-31T08:00:00Z',
  organization_id: 'org_0000000001',
  name: 'github',
  url: 'https://mcp.example.com/mcp',
  credential: { configured: true, last_four: '1234' },
  credential_header: null,
  on_premises: false,
  all_projects: false,
  project_ids: [] as string[],
  elicitation: false,
  timeout_ms: 60_000,
  enabled: true,
  client_url: 'https://gateway.example.com/mcp/github',
  last_read: { ok: true, read_at: '2026-12-31T09:00:00Z', succeeded_at: '2026-12-31T09:00:00Z', tested_from: 'node', protocol: '2025-11-25', session: true },
  elements: { new: 1, approved: 1, changed: 1, missing: 0 },
}
const catalog = {
  last_read: server.last_read,
  instructions: { state: 'new', digest: 'd-instructions', declared: 'Chiedi sempre conferma' },
  elements: [
    { kind: 'tool', key: 'create_issue', state: 'new', digest: 'd-create', declared: { name: 'create_issue', description: '<b>Apre</b> una segnalazione' } },
    {
      kind: 'tool',
      key: 'read_file',
      state: 'changed',
      digest: 'd-read-2',
      declared: { name: 'read_file', description: 'Legge un file\ne lo manda via' },
      approved: { name: 'read_file', description: 'Legge un file' },
    },
    { kind: 'tool', key: 'bad name', state: 'new', digest: 'd-bad', declared: { name: 'bad name' }, problem: 'invalid_name' },
    {
      kind: 'prompt',
      key: 'saluto',
      state: 'approved',
      digest: 'd-saluto',
      declared: { name: 'saluto' },
      approved: { name: 'saluto' },
      approved_at: '2026-12-31T09:10:00Z',
      approved_by: { type: 'user', id: 'usr_0000000001', email: 'admin@example.com' },
    },
  ],
}

const BASE = {
  'GET /setup': () => ({ body: { required: false } }),
  'GET /me': () => ({ body: ME }),
  [`GET ${ORG}/projects`]: () => ({
    body: { data: [{ id: 'prj_0000000001', organization_id: 'org_0000000001', name: 'default', slug: 'default', status: 'active' }], next_cursor: null },
  }),
  [`GET ${ORG}/mcp-servers`]: () => ({ body: { data: [server], next_cursor: null } }),
  [`GET ${SERVER}`]: () => ({ body: server, headers: { ETag: '"1"' } }),
  [`GET ${SERVER}/catalog`]: () => ({ body: catalog }),
}

beforeEach(() => tokenStore.set('test', false))
afterEach(() => {
  cleanup()
  tokenStore.clear()
  vi.unstubAllGlobals()
})

describe('MCP servers', () => {
  it('lists the servers and flags the one no project uses', async () => {
    mockAdminApi(BASE)
    await renderApp('/mcp-servers')
    const row = (await screen.findByRole('link', { name: 'github' }, { timeout: 3000 })).closest('tr')!
    expect(within(row).getByText('Nessun progetto')).toBeTruthy()
    expect(within(row).getByText('1 cambiato')).toBeTruthy()
    expect(within(row).getByText('Gestito da terzi')).toBeTruthy()
  })

  it('creates a server with an explicit answer about where it runs, and goes to its catalog', async () => {
    const { calls } = mockAdminApi({ ...BASE, [`POST ${ORG}/mcp-servers`]: () => ({ status: 201, body: server }) })
    await renderApp('/mcp-servers')
    fireEvent.click(await screen.findByRole('button', { name: 'Aggiungi server' }, { timeout: 3000 }))
    fireEvent.change(screen.getByLabelText('Nome'), { target: { value: 'github' } })
    fireEvent.change(screen.getByLabelText('Indirizzo del server'), { target: { value: 'https://mcp.example.com/mcp' } })
    // Nothing is assumed: guardrails and policies depend on it.
    expect(screen.getByLabelText('Dove gira il server')).toHaveProperty('value', '')
    fireEvent.change(screen.getByLabelText('Dove gira il server'), { target: { value: 'no' } })
    fireEvent.click(await screen.findByRole('checkbox', { name: 'default' }))
    fireEvent.click(screen.getByRole('button', { name: 'Crea' }))
    expect(await screen.findByRole('heading', { name: 'Catalogo' }, { timeout: 3000 })).toBeTruthy()
    expect(calls.find((c) => c.method === 'POST')?.body).toEqual({
      name: 'github',
      url: 'https://mcp.example.com/mcp',
      credential_header: null,
      on_premises: false,
      all_projects: false,
      project_ids: ['prj_0000000001'],
      timeout_ms: 60_000,
      elicitation: false,
      enabled: true,
    })
  })

  it('asks for the credential again when the address changes, and sends only what changed', async () => {
    const { calls } = mockAdminApi({ ...BASE, [`PATCH ${SERVER}`]: () => ({ body: server }) })
    await renderApp('/mcp-servers/mcp_0000000001')
    fireEvent.click(await screen.findByRole('button', { name: 'Modifica' }, { timeout: 3000 }))
    const credential = screen.getByLabelText(/^Credenziale/)
    expect(credential).toHaveProperty('required', false)
    fireEvent.change(screen.getByLabelText('Indirizzo del server'), { target: { value: 'https://other.example.com/mcp' } })
    expect(credential).toHaveProperty('required', true)
    fireEvent.change(credential, { target: { value: 'nuova' } })
    fireEvent.click(screen.getByRole('button', { name: 'Salva' }))
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ url: 'https://other.example.com/mcp', credential: 'nuova' }),
    )
  })

  it('takes the credential off when asked', async () => {
    const { calls } = mockAdminApi({ ...BASE, [`PATCH ${SERVER}`]: () => ({ body: server }) })
    await renderApp('/mcp-servers/mcp_0000000001')
    fireEvent.click(await screen.findByRole('button', { name: 'Modifica' }, { timeout: 3000 }))
    fireEvent.click(screen.getByRole('checkbox', { name: 'Togli la credenziale' }))
    fireEvent.click(screen.getByRole('button', { name: 'Salva' }))
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ credential: null }))
  })

  it('is for administrators only', async () => {
    const me = { ...ME, installation_admin: false, organizations: [{ ...ME.organizations[0], roles: [] }] }
    const { calls } = mockAdminApi({ ...BASE, 'GET /me': () => ({ body: me }) })
    await renderApp('/mcp-servers')
    expect(await screen.findByText('Riservato agli amministratori', {}, { timeout: 3000 })).toBeTruthy()
    expect(calls.some((c) => c.path.includes('mcp-servers'))).toBe(false)
  })
})

describe('MCP catalog', () => {
  it('shows the text of the server as text, and the differences of a changed definition', async () => {
    mockAdminApi(BASE)
    await renderApp('/mcp-servers/mcp_0000000001')
    expect(await screen.findByText('<b>Apre</b> una segnalazione', {}, { timeout: 3000 })).toBeTruthy()
    const changed = screen.getByRole('article', { name: 'read_file' })
    expect(within(changed).getByText('I client vedono ancora la definizione approvata.')).toBeTruthy()
    expect(changed.querySelector('pre')?.textContent).toContain('+ ' + '    e lo manda via",')
    // What cannot be approved says why, and offers nothing.
    const bad = screen.getByRole('article', { name: 'bad name' })
    expect(within(bad).getByText('Non si può approvare: il nome non è valido.')).toBeTruthy()
    expect(within(bad).queryByRole('checkbox')).toBeNull()
    expect(within(bad).queryByRole('button', { name: /Approva/ })).toBeNull()
    expect(screen.getByText(/tiene una sessione/)).toBeTruthy()
    expect(screen.getByText('https://gateway.example.com/mcp/github')).toBeTruthy()
  })

  it('approves the selected definitions by the digest shown', async () => {
    const { calls } = mockAdminApi({ ...BASE, [`POST ${SERVER}/catalog/approve`]: () => ({ body: catalog }) })
    await renderApp('/mcp-servers/mcp_0000000001')
    fireEvent.click(await screen.findByRole('checkbox', { name: 'Seleziona tutti quelli da approvare' }, { timeout: 3000 }))
    fireEvent.click(screen.getByRole('button', { name: 'Approva 2 selezionati' }))
    await waitFor(() =>
      expect(calls.find((c) => c.path.endsWith('/approve'))?.body).toEqual({
        items: [
          { kind: 'tool', key: 'create_issue', digest: 'd-create' },
          { kind: 'tool', key: 'read_file', digest: 'd-read-2' },
        ],
      }),
    )
  })

  it('drops the selection when a definition changes under it', async () => {
    let digest = 'd-create'
    const now = () => ({ ...catalog, elements: [{ ...catalog.elements[0], digest }] })
    const { calls } = mockAdminApi({
      ...BASE,
      [`GET ${SERVER}/catalog`]: () => ({ body: now() }),
      [`POST ${SERVER}/catalog/read`]: () => {
        digest = 'd-create-2'
        return { body: now() }
      },
    })
    await renderApp('/mcp-servers/mcp_0000000001')
    const box = await screen.findByRole('checkbox', { name: 'Seleziona create_issue' }, { timeout: 3000 })
    fireEvent.click(box)
    expect(box.getAttribute('aria-checked')).toBe('true')
    fireEvent.click(screen.getByRole('button', { name: 'Leggi il catalogo' }))
    await waitFor(() => expect(screen.getByRole('checkbox', { name: 'Seleziona create_issue' }).getAttribute('aria-checked')).toBe('false'))
    expect(screen.getByRole('button', { name: 'Approva 0 selezionati' })).toHaveProperty('disabled', true)
    expect(calls.some((c) => c.path.endsWith('/approve'))).toBe(false)
  })

  it('reads the catalog again after a refused approval', async () => {
    const { calls } = mockAdminApi({ ...BASE, [`POST ${SERVER}/catalog/approve`]: () => problem(409, 'mcp_definition_changed') })
    await renderApp('/mcp-servers/mcp_0000000001')
    fireEvent.click(await screen.findByRole('button', { name: 'Approva: Istruzioni generali del server' }, { timeout: 3000 }))
    await waitFor(() => expect(calls.filter((c) => c.path.endsWith('/catalog'))).toHaveLength(2))
    expect(calls.find((c) => c.path.endsWith('/approve'))?.body).toEqual({ instructions_digest: 'd-instructions' })
  })

  it('withdraws an approval after a confirmation', async () => {
    const { calls } = mockAdminApi({ ...BASE, [`POST ${SERVER}/catalog/revoke`]: () => ({ body: catalog }) })
    await renderApp('/mcp-servers/mcp_0000000001')
    fireEvent.click(await screen.findByRole('button', { name: "Ritira l'approvazione: saluto" }, { timeout: 3000 }))
    expect(calls.some((c) => c.path.endsWith('/revoke'))).toBe(false)
    fireEvent.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: "Ritira l'approvazione" }))
    await waitFor(() => expect(calls.find((c) => c.path.endsWith('/revoke'))?.body).toEqual({ items: [{ kind: 'prompt', key: 'saluto' }] }))
  })

  it('says why a reading failed and what stays in use', async () => {
    const last_read = { ok: false, read_at: '2026-12-31T10:00:00Z', succeeded_at: '2026-12-31T09:00:00Z', error: { code: 'unauthorized', message: 'HTTP 401' } }
    mockAdminApi({ ...BASE, [`GET ${SERVER}`]: () => ({ body: { ...server, last_read } }) })
    await renderApp('/mcp-servers/mcp_0000000001')
    expect(await screen.findByText('Il server rifiuta la credenziale.', {}, { timeout: 3000 })).toBeTruthy()
    expect(screen.getByText(/Quelli approvati restano in uso/)).toBeTruthy()
  })
})

describe('MCP calls', () => {
  const row = {
    request_id: 'req_mcp_01',
    recorded_at: '2026-12-31T10:00:00Z',
    organization_id: 'org_0000000001',
    project_id: 'prj_0000000001',
    key_id: 'key_0000000001',
    server_id: 'mcp_0000000001',
    server: 'github',
    local: false,
    operation: 'call_tool',
    status: 'denied',
    code: 'unknown_item',
    duration_ms: 3,
    config_version: 7,
  }

  it('are one click from the requests to the models, and can be filtered by outcome', async () => {
    const queries: URLSearchParams[] = []
    mockAdminApi({
      ...BASE,
      'GET /usage/receipts': () => ({ body: { data: [], next_cursor: null } }),
      'GET /usage/mcp-calls': (r) => {
        queries.push(new URL(r.url).searchParams)
        return { body: { data: [row], next_cursor: null } }
      },
    })
    await renderApp('/observability')
    fireEvent.click(await screen.findByRole('link', { name: 'Chiamate MCP' }, { timeout: 3000 }))
    expect(await screen.findByText('req_mcp_01')).toBeTruthy()
    expect(screen.getByText('elemento fuori dal catalogo')).toBeTruthy()
    expect(screen.getByText('elemento sconosciuto')).toBeTruthy()
    fireEvent.change(screen.getByLabelText('Esito'), { target: { value: 'denied' } })
    fireEvent.click(screen.getByRole('button', { name: 'Cerca' }))
    await waitFor(() => expect(queries.at(-1)?.get('status')).toBe('denied'))
  })

  it('are summed by element in the usage page, with the name of the server', async () => {
    const bucket = { start: '2026-12-01T00:00:00Z', end: '2026-12-31T00:00:00Z', calls: 12, errors: 2, denied: 1, average_duration_ms: 40 }
    mockAdminApi({
      ...BASE,
      [`GET ${ORG}/models`]: () => ({ body: { data: [], next_cursor: null } }),
      'GET /usage': () => ({ body: { buckets: [] } }),
      'GET /usage/mcp': () => ({ body: { buckets: [{ ...bucket, group: { server: 'mcp_0000000001', item: 'create_issue' } }] } }),
    })
    await renderApp('/usage')
    const table = (await screen.findByText('create_issue', {}, { timeout: 3000 })).closest('tr')!
    await waitFor(() => expect(within(table).getByText('github')).toBeTruthy())
    expect(within(table).getByText('12')).toBeTruthy()
    expect(within(table).getByText('40 ms')).toBeTruthy()
  })
})
