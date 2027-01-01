import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import { toast } from 'sonner'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { tokenStore } from '@/auth/token-store'

import { browser } from '@/pages/login-page'

import { ME, ME_SESSION, meFor, mockAdminApi, problem, renderApp } from './helpers'

const ACCESS = 'lgw_adm_secretsecretsecret1234'

// Pages the overview reads once signed in.
const ORG_READS = {
  'GET /organizations/org_0000000001/providers': () => ({ body: { data: [], next_cursor: null } }),
  'GET /organizations/org_0000000001/models': () => ({ body: { data: [], next_cursor: null } }),
  'GET /organizations/org_0000000001/config/propagation': () => ({
    body: { version: 1, nodes_total: 0, nodes_applied: 0 },
  }),
  'GET /organizations/org_0000000001/config/versions': () => ({ body: { data: [], next_cursor: null } }),
}

beforeEach(() => {
  tokenStore.clear()
  sessionStorage.clear()
  localStorage.clear()
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe('first-run setup', () => {
  it('sends the one-time token, shows the access token once, then signs in with it', async () => {
    let setupDone = false
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: !setupDone } }),
      'POST /setup': () => {
        setupDone = true
        return {
          status: 201,
          body: {
            organization_id: 'org_0000000001',
            project_id: 'prj_0000000001',
            administrator_id: 'usr_0000000001',
            access_token: {
              id: 'pat_0000000001',
              created_at: '2026-12-13T08:00:00Z',
              updated_at: '2026-12-13T08:00:00Z',
              user_id: 'usr_0000000001',
              name: 'setup',
              prefix: 'lgw_adm_secr',
              last_four: '1234',
              expires_at: '2027-03-13T08:00:00Z',
              revoked: false,
              secret: ACCESS,
            },
          },
        }
      },
      'GET /me': meFor(ACCESS),
      ...ORG_READS,
    })

    await renderApp('/')
    // The guard sends a fresh installation to the wizard.
    fireEvent.change(await screen.findByLabelText('Token di setup'), { target: { value: 'lgw_setup_onetime' } })
    fireEvent.click(screen.getByRole('button', { name: 'Avanti' }))
    fireEvent.change(screen.getByLabelText("Email dell'amministratore"), { target: { value: 'admin@example.com' } })
    fireEvent.click(screen.getByRole('button', { name: 'Completa la configurazione' }))

    expect(await screen.findByTestId('secret-value')).toHaveProperty('textContent', ACCESS)
    const setupCall = calls.find((c) => c.method === 'POST' && c.path === '/setup')
    expect(setupCall?.auth).toBe('Bearer lgw_setup_onetime')
    expect(setupCall?.body).toEqual({ administrator: { email: 'admin@example.com' } })

    // The secret can be left behind only after confirming it was saved.
    const enter = screen.getByRole('button', { name: 'Entra nella console' })
    expect(enter).toHaveProperty('disabled', true)
    fireEvent.click(screen.getByRole('checkbox', { name: 'Ho salvato il segreto' }))
    fireEvent.click(enter)

    expect(await screen.findByRole('heading', { name: 'Panoramica' })).toBeTruthy()
    expect(tokenStore.get()).toBe(ACCESS)
    // Not remembered on the device unless asked.
    expect(localStorage.getItem('lgw-access-token')).toBeNull()
    // Once the token is kept, /me is read with it.
    expect(calls.filter((c) => c.path === '/me').at(-1)?.auth).toBe(`Bearer ${ACCESS}`)
  })

  it('goes back to the token step when the control plane refuses it', async () => {
    mockAdminApi({
      'GET /setup': () => ({ body: { required: true } }),
      'POST /setup': () => problem(401, 'unauthorized'),
    })
    await renderApp('/setup')
    fireEvent.change(await screen.findByLabelText('Token di setup'), { target: { value: 'lgw_setup_wrong' } })
    fireEvent.click(screen.getByRole('button', { name: 'Avanti' }))
    fireEvent.change(screen.getByLabelText("Email dell'amministratore"), { target: { value: 'a@example.com' } })
    fireEvent.click(screen.getByRole('button', { name: 'Completa la configurazione' }))
    expect(await screen.findByText('Sessione o token mancante, scaduto o revocato.')).toBeTruthy()
    expect(screen.getByLabelText('Token di setup')).toBeTruthy()
  })
})

describe('sign-in', () => {
  it('redirects to the login page without a token and refuses an invalid one', async () => {
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': (req) =>
        req.headers.get('Authorization') === `Bearer ${ACCESS}` ? { body: ME } : problem(401, 'unauthorized'),
      ...ORG_READS,
    })
    await renderApp('/models')
    // No identity provider yet: the token form is open from the start.
    expect(await screen.findByText(/Nessun identity provider configurato/)).toBeTruthy()
    const input = await screen.findByLabelText('Token di accesso')
    fireEvent.change(input, { target: { value: 'lgw_adm_wrong' } })
    fireEvent.click(screen.getByRole('button', { name: 'Accedi con il token' }))
    expect(await screen.findByText('Sessione o token mancante, scaduto o revocato.')).toBeTruthy()
    expect(tokenStore.get()).toBeNull()

    fireEvent.change(input, { target: { value: ACCESS } })
    fireEvent.click(screen.getByRole('checkbox', { name: 'Ricorda su questo dispositivo' }))
    fireEvent.click(screen.getByRole('button', { name: 'Accedi con il token' }))
    // Back to the page that was asked for.
    expect(await screen.findByRole('heading', { name: 'Modelli' })).toBeTruthy()
    expect(localStorage.getItem('lgw-access-token')).toBe(ACCESS)
  })

  it('ends the session when the token is revoked elsewhere', async () => {
    tokenStore.set(ACCESS, false)
    let revoked = false
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => (revoked ? problem(401, 'unauthorized') : { body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/projects': () => problem(401, 'unauthorized'),
    })
    await renderApp('/')
    expect(await screen.findByRole('heading', { name: 'Panoramica' })).toBeTruthy()
    revoked = true
    fireEvent.click(screen.getByRole('link', { name: 'Chiavi API' }))
    expect(await screen.findByLabelText('Token di accesso')).toBeTruthy()
    expect(tokenStore.get()).toBeNull()
  })

  it('offers one button per identity provider and sends the browser to the chosen one', async () => {
    const go = vi.spyOn(browser, 'go').mockImplementation(() => {})
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => problem(401, 'unauthorized'),
      'GET /auth/identity-providers': () => ({
        body: {
          data: [
            { id: 'idp_1', display_name: 'Google', kind: 'google', organization_name: 'Acme' },
            { id: 'idp_2', display_name: 'Microsoft', kind: 'oidc', organization_name: 'Globex' },
          ],
        },
      }),
      'POST /auth/login': () => ({
        body: { authorization_url: 'https://accounts.google.com/o/oauth2/v2/auth?x=1', identity_providers: [] },
      }),
    })
    await renderApp('/keys')
    // Providers of two organizations: each button names its organization too.
    expect(await screen.findByRole('button', { name: /Accedi con Microsoft\s*Globex/ })).toBeTruthy()
    // The token form stays folded while there are providers.
    expect(screen.queryByLabelText('Token di accesso')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: /Accedi con Google\s*Acme/ }))
    await waitFor(() => expect(go).toHaveBeenCalledWith('https://accounts.google.com/o/oauth2/v2/auth?x=1'))
    const post = calls.find((c) => c.path === '/auth/login')
    expect(post?.body).toEqual({ identity_provider_id: 'idp_1', return_to: '/keys' })
    expect(post?.csrf).toBe('1')
  })

  it('explains a refused OIDC login', async () => {
    mockAdminApi({ 'GET /setup': () => ({ body: { required: false } }), 'GET /me': () => problem(401, 'unauthorized') })
    await renderApp('/login?error=not_a_member')
    expect(await screen.findByText("Non sei membro dell'organizzazione. Chiedi un invito a un amministratore.")).toBeTruthy()
  })

  it('tells who was deactivated, instead of inviting to try again', async () => {
    mockAdminApi({ 'GET /setup': () => ({ body: { required: false } }), 'GET /me': () => problem(401, 'unauthorized') })
    await renderApp('/login?error=member_deactivated')
    expect(await screen.findByText(/^Il tuo accesso a questa organizzazione è stato disattivato/)).toBeTruthy()
  })

  it('uses the session cookie of an OIDC login and ends it at logout', async () => {
    let loggedOut = false
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': (req) => (!loggedOut && !req.headers.get('Authorization') ? { body: ME_SESSION } : problem(401, 'unauthorized')),
      'POST /auth/logout': () => {
        loggedOut = true
        return { status: 204 }
      },
      ...ORG_READS,
    })
    await renderApp('/')
    expect(await screen.findByRole('heading', { name: 'Panoramica' })).toBeTruthy()
    expect(tokenStore.get()).toBeNull()
    fireEvent.pointerDown(screen.getByRole('button', { name: 'Utente' }), { button: 0, ctrlKey: false })
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Esci' }))
    expect(await screen.findByLabelText('Token di accesso')).toBeTruthy()
    const logout = calls.find((c) => c.path === '/auth/logout')
    expect(logout?.auth).toBeNull()
    expect(logout?.csrf).toBe('1')
  })
})

describe('organizations', () => {
  it('hides the organization switcher while the default organization is the only one', async () => {
    tokenStore.set(ACCESS, false)
    mockAdminApi({ 'GET /setup': () => ({ body: { required: false } }), 'GET /me': () => ({ body: ME }), ...ORG_READS })
    await renderApp('/')
    await screen.findByRole('heading', { name: 'Panoramica' })
    expect(screen.queryByRole('button', { name: 'Organizzazione' })).toBeNull()
  })
})

describe('keys', () => {
  it('creates a key with an Idempotency-Key and shows its secret once', async () => {
    tokenStore.set(ACCESS, false)
    const key = {
      id: 'key_0000000001',
      created_at: '2026-12-13T08:00:00Z',
      updated_at: '2026-12-13T08:00:00Z',
      organization_id: 'org_0000000001',
      project_id: 'prj_0000000001',
      name: 'claude-code',
      prefix: 'lgw_ab12',
      last_four: 'wxyz',
      status: 'active',
    }
    let created = false
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/projects': () => ({
        body: {
          data: [
            {
              id: 'prj_0000000001',
              created_at: '2026-12-13T08:00:00Z',
              updated_at: '2026-12-13T08:00:00Z',
              organization_id: 'org_0000000001',
              name: 'default',
              slug: 'default',
              status: 'active',
              is_default: true,
            },
          ],
          next_cursor: null,
        },
      }),
      'GET /organizations/org_0000000001/projects/prj_0000000001/keys': () => ({
        body: { data: created ? [key] : [], next_cursor: null },
      }),
      'GET /installation/client-access': () => ({ body: { gateway_url: 'https://llm.example.com' } }),
      'POST /organizations/org_0000000001/projects/prj_0000000001/keys': () => {
        created = true
        return { status: 201, body: { ...key, secret: 'lgw_ab12_full_secret_wxyz' }, headers: { 'x-gateway-config-version': '7' } }
      },
    })
    await renderApp('/keys')
    // A single default project: no project selector.
    await screen.findByText('Nessuna chiave')
    expect(screen.queryByLabelText('Progetto')).toBeNull()
    fireEvent.click(screen.getAllByRole('button', { name: 'Nuova chiave' })[0])
    fireEvent.change(await screen.findByLabelText('Nome'), { target: { value: 'claude-code' } })
    fireEvent.click(screen.getByRole('button', { name: 'Crea chiave' }))
    expect((await screen.findByTestId('secret-value')).textContent).toBe('lgw_ab12_full_secret_wxyz')
    // Where to point the clients, next to the key; the link keeps the key on screen.
    expect(screen.getByText('https://llm.example.com')).toBeTruthy()
    expect(screen.getAllByText('https://llm.example.com/v1')).toHaveLength(2)
    expect(screen.getByRole('link', { name: /Tutti gli endpoint e le guide/ }).getAttribute('target')).toBe('_blank')
    const post = calls.find((c) => c.method === 'POST')
    expect(post?.body).toEqual({ name: 'claude-code', expires_at: null, allowed_models: [] })
    await waitFor(() => expect(screen.getByText('lgw_ab12…wxyz')).toBeTruthy())
  })
})

describe('users and access', () => {
  const ACCESS_READS = {
    'GET /organizations/org_0000000001/members': () => ({
      body: {
        data: [
          {
            user_id: 'usr_0000000001',
            organization_id: 'org_0000000001',
            email: 'admin@example.com',
            display_name: 'Admin',
            active: true,
            active_keys: [],
            roles: ['org_admin'],
            payload_reader: false,
            projects: [],
            created_at: '2026-12-13T08:00:00Z',
            updated_at: '2026-12-13T08:00:00Z',
          },
        ],
        next_cursor: null,
      },
    }),
    'GET /organizations/org_0000000001/invitations': () => ({ body: { data: [], next_cursor: null } }),
    'GET /organizations/org_0000000001/sessions': () => ({ body: { data: [], next_cursor: null } }),
    'GET /organizations/org_0000000001/directory': () => ({
      status: 404,
      body: { type: 'about:blank', title: 'Not Found', status: 404, code: 'not_found' },
    }),
    'GET /organizations/org_0000000001/projects': () => ({ body: { data: [], next_cursor: null } }),
    'GET /organizations/org_0000000001': () => ({
      body: {
        id: 'org_0000000001',
        name: 'default',
        allowed_email_domains: ['example.com'],
        settings: { members_can_create_keys: true },
        created_at: '2026-12-13T08:00:00Z',
        updated_at: '2026-12-13T08:00:00Z',
      },
    }),
  }

  it('adds a Google identity provider limited to the domains of the organization', async () => {
    tokenStore.set(ACCESS, false)
    let created = false
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      ...ACCESS_READS,
      'GET /organizations/org_0000000001/identity-providers': () => ({ body: { data: [], next_cursor: null } }),
      'POST /organizations/org_0000000001/identity-providers': (_req, body) => {
        created = true
        return {
          status: 201,
          headers: { ETag: '"1"', 'X-Config-Version': '2' },
          body: { id: 'idp_0000000001', ...(body as object) },
        }
      },
    })
    await renderApp('/access')
    expect(await screen.findByText('Nessun identity provider')).toBeTruthy()
    expect(await screen.findByText('admin@example.com')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Aggiungi identity provider' }))
    fireEvent.change(await screen.findByLabelText('Client ID'), { target: { value: 'abc.apps.googleusercontent.com' } })
    fireEvent.change(screen.getByLabelText('Client secret'), { target: { value: 'not-a-real-secret' } })
    expect(screen.queryByLabelText('Emittente (issuer)')).toBeNull()
    await screen.findByText(/Tra quelli dell'organizzazione: example\.com/)
    fireEvent.click(screen.getByRole('button', { name: 'Crea' }))
    await waitFor(() => expect(created).toBe(true))
    const post = calls.find((c) => c.method === 'POST' && c.path.endsWith('/identity-providers'))
    expect(post?.body).toMatchObject({
      kind: 'google',
      display_name: 'Google',
      client_id: 'abc.apps.googleusercontent.com',
      client_secret: 'not-a-real-secret',
      allowed_email_domains: ['example.com'],
      scopes: ['openid', 'email', 'profile'],
      group_role_mappings: [],
    })
    expect(post?.body).not.toHaveProperty('issuer')
  })

  it('grants the payload reader permission from the roles of a member', async () => {
    tokenStore.set(ACCESS, false)
    const bea = {
      user_id: 'usr_0000000002',
      organization_id: 'org_0000000001',
      email: 'bea@example.com',
      display_name: 'Bea',
      active: true,
      active_keys: [],
      roles: ['auditor'],
      payload_reader: false,
      projects: [],
      created_at: '2026-12-13T08:00:00Z',
      updated_at: '2026-12-13T08:00:00Z',
    }
    let current = bea
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      ...ACCESS_READS,
      'GET /organizations/org_0000000001/members': () => ({ body: { data: [current], next_cursor: null } }),
      'GET /organizations/org_0000000001/identity-providers': () => ({ body: { data: [], next_cursor: null } }),
      'GET /organizations/org_0000000001/members/usr_0000000002': () => ({ body: current, headers: { ETag: '"3"' } }),
      'PATCH /organizations/org_0000000001/members/usr_0000000002': (_req, body) => {
        current = { ...current, ...(body as object) }
        return { body: current, headers: { ETag: '"4"' } }
      },
    })
    await renderApp('/access')
    expect(await screen.findByText('bea@example.com')).toBeTruthy()
    expect(screen.queryByText('Lettore di payload')).toBeNull()
    fireEvent.pointerDown(screen.getByRole('button', { name: 'Azioni per Bea' }), { button: 0, ctrlKey: false })
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Modifica ruoli' }))
    const reader = await screen.findByRole('checkbox', { name: 'Lettore di payload' })
    expect(reader.getAttribute('aria-checked')).toBe('false')
    fireEvent.click(reader)
    fireEvent.click(screen.getByRole('button', { name: 'Salva' }))
    await waitFor(() => expect(calls.some((c) => c.method === 'PATCH')).toBe(true))
    const patch = calls.find((c) => c.method === 'PATCH')
    expect(patch?.body).toEqual({ roles: ['auditor'], projects: [], payload_reader: true })
    // The table marks who can read payloads.
    expect(await screen.findByText('Lettore di payload')).toBeTruthy()
  })

  const SESSION = {
    id: 'ses_0000000002',
    user_id: 'usr_0000000002',
    email: 'bea@example.com',
    display_name: 'Bea',
    organization_id: 'org_0000000001',
    identity_provider: 'Google',
    current: false,
    created_at: '2026-12-13T08:00:00Z',
    last_seen_at: '2026-12-13T08:30:00Z',
    expires_at: '2026-12-13T20:00:00Z',
    ip: '192.0.2.7',
    user_agent: 'Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0',
  }

  it('deactivates who leaves, and says which keys go on working', async () => {
    const said = vi.spyOn(toast, 'success')
    tokenStore.set(ACCESS, false)
    let bea = {
      user_id: 'usr_0000000002',
      email: 'bea@example.com',
      display_name: 'Bea',
      active: true,
      active_keys: [{ project_id: 'prj_0000000001', count: 2 }],
      roles: ['auditor'],
      payload_reader: false,
      projects: [],
      updated_at: '2026-12-13T08:00:00Z',
    }
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      ...ACCESS_READS,
      'GET /organizations/org_0000000001/members': () => ({ body: { data: [bea], next_cursor: null } }),
      'GET /organizations/org_0000000001/identity-providers': () => ({ body: { data: [], next_cursor: null } }),
      'GET /organizations/org_0000000001/members/usr_0000000002': () => ({ body: bea, headers: { ETag: '"3"' } }),
      'PATCH /organizations/org_0000000001/members/usr_0000000002': (_req, body) => {
        bea = { ...bea, ...(body as object) }
        return { body: bea, headers: { ETag: '"4"' } }
      },
    })
    await renderApp('/access')
    await screen.findByText('bea@example.com')
    const menu = async () =>
      fireEvent.pointerDown(await screen.findByRole('button', { name: 'Azioni per Bea' }), { button: 0, ctrlKey: false })
    await menu()
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Disattiva' }))
    expect(await screen.findByText(/Ha creato 2 chiavi API ancora attive/)).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Disattiva' }))
    await waitFor(() => expect(said).toHaveBeenCalledWith('Persona disattivata'))
    expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ active: false })
    expect(await screen.findByText('Disattivato')).toBeTruthy()
    expect(screen.getByText('2 chiavi attive')).toBeTruthy()
    await menu()
    expect(await screen.findByRole('menuitem', { name: 'Riattiva' })).toBeTruthy()
    expect(screen.queryByRole('menuitem', { name: 'Modifica ruoli' })).toBeNull()
  })

  const DIRECTORY = {
    id: 'dir_0000000001',
    organization_id: 'org_0000000001',
    display_name: 'Entra ID',
    base_url: 'https://gateway.example.com/scim/v2',
    group_role_mappings: [] as unknown[],
    tokens: [] as unknown[],
    people: { active: 3, deactivated: 1 },
    groups: 1,
    only_managed_administrators: true,
    created_at: '2026-12-13T08:00:00Z',
    updated_at: '2026-12-13T08:00:00Z',
  }

  it('keeps the projects of a group mapping when an identity provider is saved', async () => {
    tokenStore.set(ACCESS, false)
    const group_role_mappings = [
      { claim: 'groups', value: 'dev', roles: [], projects: [{ project_id: 'prj_0000000001', role: 'project_member' }] },
      { claim: 'groups', value: 'ops', roles: ['org_admin', 'auditor'], projects: [] },
    ]
    const idp = {
      id: 'idp_0000000001',
      kind: 'oidc',
      display_name: 'Entra',
      issuer: 'https://login.example.com',
      client_id: 'client',
      scopes: ['openid', 'email', 'profile'],
      allowed_email_domains: ['example.com'],
      client_secret: { last_four: 'cret' },
      group_role_mappings,
      enabled: true,
    }
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      ...ACCESS_READS,
      'GET /organizations/org_0000000001/identity-providers': () => ({ body: { data: [idp], next_cursor: null } }),
      'GET /organizations/org_0000000001/identity-providers/idp_0000000001': () => ({ body: idp, headers: { ETag: '"2"' } }),
      'PATCH /organizations/org_0000000001/identity-providers/idp_0000000001': () => ({ body: idp, headers: { ETag: '"3"' } }),
    })
    await renderApp('/access')
    fireEvent.pointerDown(await screen.findByRole('button', { name: 'Azioni per Entra' }), { button: 0, ctrlKey: false })
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Modifica' }))
    expect(await screen.findByText(/: Membro$/)).toBeTruthy()
    fireEvent.change(screen.getByLabelText('Nome mostrato'), { target: { value: 'Entra ID' } })
    fireEvent.click(screen.getByRole('button', { name: 'Salva' }))
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'PATCH')?.body).toMatchObject({ display_name: 'Entra ID', group_role_mappings }),
    )
  })

  it('connects a directory, gives it a token and maps its groups', async () => {
    tokenStore.set(ACCESS, false)
    let directory: typeof DIRECTORY | null = null
    const token = { id: 'dtk_0000000001', prefix: 'lgw_scim_ab12', last_four: 'wxyz', created_at: '2026-12-13T08:00:00Z', last_used_at: null }
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      ...ACCESS_READS,
      'GET /organizations/org_0000000001/identity-providers': () => ({ body: { data: [], next_cursor: null } }),
      'GET /organizations/org_0000000001/directory': () =>
        directory
          ? { body: directory, headers: { ETag: '"7"' } }
          : { status: 404, body: { type: 'about:blank', title: 'Not Found', status: 404, code: 'not_found' } },
      'GET /organizations/org_0000000001/directory/groups': () => ({
        body: { data: [{ id: 'grp_0000000001', display_name: 'LGW Audit', members: 2, mapped: false }], next_cursor: null },
      }),
      'POST /organizations/org_0000000001/directory': () => {
        directory = DIRECTORY
        return { status: 201, body: directory, headers: { ETag: '"1"' } }
      },
      'POST /organizations/org_0000000001/directory/tokens': () => {
        directory = { ...DIRECTORY, tokens: [token] }
        return { status: 201, body: { ...token, secret: 'lgw_scim_not-a-real-secret' } }
      },
      'PATCH /organizations/org_0000000001/directory': (_req, body) => {
        directory = { ...DIRECTORY, tokens: [token], ...(body as object) }
        return { body: directory, headers: { ETag: '"8"' } }
      },
    })
    await renderApp('/access')
    expect(await screen.findByText('Nessuna directory collegata')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Collega una directory' }))
    fireEvent.change(await screen.findByLabelText('Nome'), { target: { value: 'Entra ID' } })
    fireEvent.click(screen.getByRole('button', { name: 'Collega una directory' }))
    expect(await screen.findByText('https://gateway.example.com/scim/v2')).toBeTruthy()
    expect(screen.getByText('3 attive, 1 disattivate')).toBeTruthy()
    expect(screen.getByText(/Tienine uno d'emergenza/)).toBeTruthy()

    fireEvent.click(screen.getByRole('button', { name: 'Crea token' }))
    expect((await screen.findByTestId('secret-value')).textContent).toBe('lgw_scim_not-a-real-secret')
    fireEvent.click(screen.getByRole('checkbox'))
    fireEvent.click(screen.getAllByRole('button', { name: 'Chiudi' })[0])
    expect(await screen.findByText('Mai usato')).toBeTruthy()
    expect(screen.queryByText('lgw_scim_not-a-real-secret')).toBeNull()

    expect(screen.getByText('Gruppi arrivati senza associazione: LGW Audit.')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Associa un gruppo' }))
    fireEvent.change(await screen.findByLabelText('Gruppo'), { target: { value: 'LGW Audit' } })
    fireEvent.click(screen.getByRole('checkbox', { name: 'Auditor' }))
    fireEvent.click(screen.getByRole('button', { name: 'Salva' }))
    await waitFor(() => expect(calls.some((c) => c.method === 'PATCH')).toBe(true))
    expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({
      group_role_mappings: [{ group: 'LGW Audit', roles: ['auditor'], projects: [] }],
    })
    expect(await screen.findByRole('button', { name: "Modifica l'associazione di LGW Audit" })).toBeTruthy()
  })

  it('leaves the roles of managed people to the directory', async () => {
    tokenStore.set(ACCESS, false)
    const managed = (id: string, name: string, active: boolean) => ({
      user_id: id,
      email: `${name.toLowerCase()}@example.com`,
      display_name: name,
      active,
      managed: true,
      active_keys: [],
      roles: ['auditor'],
      payload_reader: false,
      projects: [],
      updated_at: '2026-12-13T08:00:00Z',
    })
    const bea = managed('usr_0000000002', 'Bea', true)
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      ...ACCESS_READS,
      'GET /organizations/org_0000000001/members': () => ({
        body: { data: [bea, managed('usr_0000000003', 'Carlo', false)], next_cursor: null },
      }),
      'GET /organizations/org_0000000001/identity-providers': () => ({ body: { data: [], next_cursor: null } }),
      'GET /organizations/org_0000000001/members/usr_0000000002': () => ({ body: bea, headers: { ETag: '"3"' } }),
      'PATCH /organizations/org_0000000001/members/usr_0000000002': () => ({ body: bea, headers: { ETag: '"4"' } }),
    })
    await renderApp('/access')
    expect(await screen.findAllByText('Dalla directory')).toHaveLength(2)
    // Out: only the directory brings them back.
    expect(screen.queryByRole('button', { name: 'Azioni per Carlo' })).toBeNull()
    fireEvent.pointerDown(screen.getByRole('button', { name: 'Azioni per Bea' }), { button: 0, ctrlKey: false })
    expect(await screen.findByRole('menuitem', { name: 'Disattiva' })).toBeTruthy()
    expect(screen.queryByRole('menuitem', { name: "Rimuovi dall'organizzazione" })).toBeNull()
    fireEvent.click(screen.getByRole('menuitem', { name: 'Permessi aggiuntivi' }))
    fireEvent.click(await screen.findByRole('checkbox', { name: 'Lettore di payload' }))
    expect(screen.queryByRole('checkbox', { name: 'Auditor' })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Salva' }))
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ payload_reader: true }))
  })

  it('names an administrator of an organization left without one', async () => {
    const said = vi.spyOn(toast, 'success')
    tokenStore.set(ACCESS, false)
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      ...ACCESS_READS,
      'GET /organizations': () => ({
        body: {
          data: [{ id: 'org_0000000002', name: 'Other', slug: 'other', status: 'active', allowed_email_domains: ['other.example'], settings: {} }],
          next_cursor: null,
        },
      }),
      'POST /organizations/org_0000000002/administrators': () => ({ body: { email: 'dora@other.example', outcome: 'invited' } }),
    })
    await renderApp('/organizations')
    fireEvent.click(await screen.findByRole('button', { name: 'Nomina un admin di Other' }))
    fireEvent.change(await screen.findByLabelText('Email'), { target: { value: 'dora@other.example' } })
    fireEvent.click(screen.getByRole('button', { name: 'Nomina' }))
    await waitFor(() => expect(said).toHaveBeenCalledWith('Invito creato: dora@other.example diventa admin al primo accesso'))
    expect(calls.find((c) => c.method === 'POST')?.body).toEqual({ email: 'dora@other.example' })
  })

  it('closes a session of the organization', async () => {
    const said = vi.spyOn(toast, 'success')
    tokenStore.set(ACCESS, false)
    let open = [{ ...SESSION, id: 'ses_0000000003', display_name: 'Admin', current: true }, SESSION]
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      ...ACCESS_READS,
      'GET /organizations/org_0000000001/identity-providers': () => ({ body: { data: [], next_cursor: null } }),
      'GET /organizations/org_0000000001/sessions': () => ({ body: { data: open, next_cursor: null } }),
      'DELETE /organizations/org_0000000001/sessions/ses_0000000002': () => {
        open = open.slice(0, 1)
        return { status: 204, body: null }
      },
    })
    await renderApp('/access')
    // The one in use has no button: it ends with the logout.
    expect(await screen.findAllByRole('button', { name: /Chiudi la sessione/ })).toHaveLength(1)
    fireEvent.click(screen.getByRole('button', { name: 'Chiudi la sessione Firefox, Linux di Bea' }))
    fireEvent.click(await screen.findByRole('button', { name: 'Chiudi sessione' }))
    await waitFor(() => expect(said).toHaveBeenCalledWith('Sessione chiusa'))
    expect(calls.some((c) => c.method === 'DELETE')).toBe(true)
    await waitFor(() => expect(screen.queryByText('bea@example.com')).toBeTruthy())
    await waitFor(() => expect(screen.queryByRole('button', { name: /Chiudi la sessione/ })).toBeNull())
  })

  it('closes the other sessions from the account page', async () => {
    const said = vi.spyOn(toast, 'success')
    tokenStore.set(ACCESS, false)
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /me/access-tokens': () => ({ body: { data: [], next_cursor: null } }),
      'GET /me/sessions': () => ({ body: { data: [{ ...SESSION, current: true }, { ...SESSION, id: 'ses_0000000004' }] } }),
      'DELETE /me/sessions': () => ({ status: 204, body: null }),
    })
    await renderApp('/account')
    fireEvent.click(await screen.findByRole('button', { name: 'Chiudi le altre' }))
    fireEvent.click(await screen.findByRole('button', { name: 'Chiudi le altre' }))
    await waitFor(() => expect(said).toHaveBeenCalledWith('Altre sessioni chiuse'))
    expect(calls.some((c) => c.method === 'DELETE' && c.path === '/me/sessions')).toBe(true)
  })

  it('shows an auditor only the pages of the role', async () => {
    const auditor = {
      ...ME_SESSION,
      installation_admin: false,
      organizations: [{ ...ME.organizations[0], roles: ['auditor'], projects: [] }],
    }
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: auditor }),
      ...ORG_READS,
    })
    await renderApp('/access')
    expect(await screen.findByText("Solo gli admin dell'organizzazione gestiscono utenti e accessi.")).toBeTruthy()
    expect(screen.getByRole('link', { name: 'Audit' })).toBeTruthy()
    expect(screen.getByRole('link', { name: 'Chiavi API' })).toBeTruthy()
    expect(screen.queryByRole('link', { name: 'Utenti e accessi' })).toBeNull()
    expect(screen.queryByRole('link', { name: 'Provider' })).toBeNull()
    expect(screen.queryByRole('link', { name: 'Installazione' })).toBeNull()
  })
})

describe('providers', () => {
  const PROVIDER = {
    id: 'prv_0000000001',
    created_at: '2026-12-15T08:00:00Z',
    updated_at: '2026-12-15T08:00:00Z',
    organization_id: 'org_0000000001',
    name: 'Ollama',
    family: 'ollama',
    base_url: 'http://127.0.0.1:11434',
    on_premises: true,
    credential: { configured: false },
    timeouts: { connect_ms: 2000, first_byte_ms: 120000, stream_idle_ms: 300000, total_ms: 900000 },
    enabled: true,
    health: { status: 'unknown' },
    traffic: { via: 'direct', address: 'http://127.0.0.1:11434' },
    capability_defaults: { chat: true, tools: false, structured_output: true },
    default_context_window: null,
  }

  it('counts the deployments of each provider and leads a new one to its deployments', async () => {
    tokenStore.set(ACCESS, false)
    const GOOGLE = { ...PROVIDER, id: 'prv_0000000002', name: 'Google', family: 'google', traffic: { via: 'bifrost' } }
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/providers': () => ({ body: { data: [PROVIDER], next_cursor: null } }),
      'GET /organizations/org_0000000001/providers/prv_0000000001/deployments': () => ({
        body: { data: [{ id: 'dep_0000000001', name: 'qwen', upstream_model: 'qwen', enabled: true }], next_cursor: null },
      }),
      'POST /organizations/org_0000000001/providers': () => ({ status: 201, body: GOOGLE }),
      'GET /organizations/org_0000000001/providers/prv_0000000002': () => ({ body: GOOGLE }),
      'GET /organizations/org_0000000001/providers/prv_0000000002/deployments': () => ({
        body: { data: [], next_cursor: null },
      }),
    })
    await renderApp('/providers')

    // The count links to the provider page, like the name and the menu.
    const count = await screen.findByRole('link', { name: '1 deployment' })
    expect(count.getAttribute('href')).toBe('/providers/prv_0000000001')
    fireEvent.pointerDown(screen.getByRole('button', { name: 'Azioni per Ollama' }), { button: 0, ctrlKey: false })
    expect((await screen.findByRole('menuitem', { name: 'Deployment' })).getAttribute('href')).toBe(
      '/providers/prv_0000000001',
    )
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' })

    // Creating a provider opens its page, where the next step is the first deployment.
    fireEvent.click(screen.getByRole('button', { name: 'Aggiungi provider' }))
    fireEvent.change(await screen.findByLabelText('Nome'), { target: { value: 'Google' } })
    fireEvent.change(screen.getByLabelText('Tipo'), { target: { value: 'google' } })
    fireEvent.click(screen.getByRole('button', { name: 'Crea' }))
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path.endsWith('/providers'))).toBe(true))
    // A vendor family is never in house: the form does not ask, nor send it.
    expect(calls.find((c) => c.method === 'POST' && c.path.endsWith('/providers'))?.body).not.toHaveProperty('on_premises')
    expect(await screen.findByText(/finché non ne ha uno, nessun modello logico lo può usare/)).toBeTruthy()
    expect(screen.getAllByRole('button', { name: 'Aggiungi deployment' })).toHaveLength(2)
  })

  it('asks where an OpenAI-compatible server runs, and starts Ollama in house', async () => {
    tokenStore.set(ACCESS, false)
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/providers': () => ({ body: { data: [], next_cursor: null } }),
      'POST /organizations/org_0000000001/providers': (_req, body) => ({
        status: 201,
        body: { ...PROVIDER, id: 'prv_0000000009', ...(body as object) },
      }),
      'GET /organizations/org_0000000001/providers/prv_0000000009': () => ({ body: PROVIDER }),
      'GET /organizations/org_0000000001/providers/prv_0000000009/deployments': () => ({
        body: { data: [], next_cursor: null },
      }),
    })
    await renderApp('/providers')
    fireEvent.click((await screen.findAllByRole('button', { name: 'Aggiungi provider' }))[0])
    const where = (await screen.findByLabelText('Dove gira il server')) as HTMLSelectElement
    // Ollama, the first family offered, starts in house.
    expect(where.value).toBe('yes')
    // openai_compatible may be either: no default, the admin chooses.
    fireEvent.change(screen.getByLabelText('Tipo'), { target: { value: 'openai_compatible' } })
    expect(where.value).toBe('')
    expect(where.required).toBe(true)
    expect(screen.getByText(/può essere in casa o di un fornitore esterno/)).toBeTruthy()
    fireEvent.change(where, { target: { value: 'no' } })
    fireEvent.change(screen.getByLabelText('Nome'), { target: { value: 'Terzi' } })
    fireEvent.change(screen.getByLabelText('URL base'), { target: { value: 'https://llm.example.com' } })
    fireEvent.click(screen.getByRole('button', { name: 'Crea' }))
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path.endsWith('/providers'))).toBe(true))
    expect(calls.find((c) => c.method === 'POST' && c.path.endsWith('/providers'))?.body).toMatchObject({
      family: 'openai_compatible',
      on_premises: false,
    })
  })

  it('shows the configuration warnings of a model in its form', async () => {
    tokenStore.set(ACCESS, false)
    const warning =
      'embeddings use only the targets with nomic-embed-text, the upstream model of the first embedding target: dep_0000000002 never serve embeddings'
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/models': () => ({
        body: {
          data: [
            {
              id: 'lmd_0000000001',
              organization_id: 'org_0000000001',
              name: 'embed-mixed',
              route: { strategy: 'priority', targets: [], fallback_on: ['connect_error'], max_attempts: 3 },
              enabled: true,
              warnings: [warning],
              created_at: '2026-12-16T09:00:00Z',
              updated_at: '2026-12-16T09:00:00Z',
            },
          ],
          next_cursor: null,
        },
      }),
    })
    await renderApp('/models')
    fireEvent.pointerDown(await screen.findByRole('button', { name: 'Azioni per embed-mixed' }), { button: 0, ctrlKey: false })
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Modifica' }))
    const dialog = await screen.findByRole('dialog')
    expect(within(dialog).getByText('Avvisi di configurazione')).toBeTruthy()
    expect(within(dialog).getByText(warning)).toBeTruthy()
  })

  it('reads the models of an Ollama server as the form opens and fills it', async () => {
    tokenStore.set(ACCESS, false)
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/providers/prv_0000000001': () => ({ body: PROVIDER, headers: { etag: '"1"' } }),
      'GET /organizations/org_0000000001/providers/prv_0000000001/deployments': () => ({
        body: { data: [], next_cursor: null },
      }),
      'POST /organizations/org_0000000001/providers/prv_0000000001/test': () => ({
        body: {
          ok: true,
          latency_ms: 4,
          models: ['qwen4:64k', 'minimax-m3:cloud'],
          catalog: [
            {
              id: 'qwen4:64k',
              capabilities: {
                chat: true,
                tools: true,
                vision: true,
                reasoning: true,
                embeddings: false,
                context_window: 65536,
                max_context_window: 1048576,
              },
              parameter_size: '56.4B',
              quantization: 'Q4_K_M',
            },
            {
              id: 'minimax-m3:cloud',
              capabilities: { chat: true, tools: true },
              remote_host: 'https://ollama.com:443',
            },
          ],
          default_context_window: { value: 262144, model: 'minimax-m3:cloud' },
        },
      }),
      'POST /organizations/org_0000000001/providers/prv_0000000001/deployments': (_req, body) => ({
        status: 201,
        body: { id: 'dep_0000000001', ...(body as object) },
        headers: { 'x-gateway-config-version': '8' },
      }),
    })
    await renderApp('/providers/prv_0000000001')
    await screen.findByText('http://127.0.0.1:11434')
    fireEvent.click(screen.getAllByRole('button', { name: 'Aggiungi deployment' })[0])

    // "Default" says what the family gives.
    const tools = (await screen.findByLabelText('Strumenti')) as HTMLSelectElement
    expect(tools.selectedOptions[0].textContent).toBe('Predefinito (No)')

    // The list arrives without asking; the button reads it again.
    const choice = await screen.findByLabelText('Modelli trovati: 2')
    // The provider does not know the server default yet: the loaded model shows it.
    expect(screen.getByText(/Il server usa 262.144 token come contesto predefinito/)).toBeTruthy()
    expect(screen.getByText(/Vuoto: sconosciuto, finché il provider/)).toBeTruthy()
    const tests = () => calls.filter((c) => c.method === 'POST' && c.path.endsWith('/test')).length
    expect(tests()).toBe(1)
    fireEvent.click(screen.getByRole('button', { name: 'Ricarica i modelli' }))
    await waitFor(() => expect(tests()).toBe(2))
    expect(screen.getByRole('option', { name: 'minimax-m3:cloud · remoto' })).toBeTruthy()

    // A cloud model is flagged: its requests leave the server, so it is not local.
    const remote = screen.getByRole('switch', { name: 'Esecuzione remota' })
    expect(remote.getAttribute('aria-checked')).toBe('false')
    fireEvent.change(choice, { target: { value: 'minimax-m3:cloud' } })
    expect(await screen.findByText(/le richieste proseguono verso https:\/\/ollama.com:443/)).toBeTruthy()
    expect(remote.getAttribute('aria-checked')).toBe('true')

    fireEvent.change(choice, { target: { value: 'qwen4:64k' } })
    expect((screen.getByLabelText('Nome') as HTMLInputElement).value).toBe('qwen4:64k')
    expect(tools.value).toBe('yes')
    expect(screen.queryByText(/le richieste proseguono/)).toBeNull()
    expect(remote.getAttribute('aria-checked')).toBe('false')

    fireEvent.click(screen.getByRole('button', { name: 'Crea' }))
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path.endsWith('/deployments'))).toBe(true))
    const post = calls.find((c) => c.method === 'POST' && c.path.endsWith('/deployments'))
    expect(post?.body).toEqual({
      name: 'qwen4:64k',
      upstream_model: 'qwen4:64k',
      enabled: true,
      capabilities: {
        chat: true,
        tools: true,
        vision: true,
        reasoning: true,
        embeddings: false,
        context_window: 65536,
        max_context_window: 1048576,
      },
      remote_execution: false,
    })
  })

  it('reads the server default context and saves it on the provider', async () => {
    tokenStore.set(ACCESS, false)
    const deployment = {
      id: 'dep_0000000003',
      created_at: '2026-12-15T08:00:00Z',
      updated_at: '2026-12-15T08:00:00Z',
      organization_id: 'org_0000000001',
      provider_id: 'prv_0000000001',
      name: 'gemma',
      upstream_model: 'gemma4-coding:12b',
      capabilities: { chat: true, max_context_window: 262144 },
      capability_overrides: { max_context_window: 262144 },
      enabled: true,
    }
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/providers/prv_0000000001': () => ({ body: PROVIDER, headers: { etag: '"1"' } }),
      'GET /organizations/org_0000000001/providers/prv_0000000001/deployments': () => ({
        body: { data: [deployment], next_cursor: null },
      }),
      'POST /organizations/org_0000000001/providers/prv_0000000001/test': () => ({
        body: { ok: true, models: [], catalog: [], default_context_window: { value: 262144, model: 'qwen4:35b-a3b-q4_K_M' } },
      }),
      'PATCH /organizations/org_0000000001/providers/prv_0000000001': (_req, body) => ({
        body: { ...PROVIDER, ...(body as object) },
        headers: { etag: '"2"', 'x-gateway-config-version': '10' },
      }),
    })
    await renderApp('/providers/prv_0000000001')
    // Neither the provider nor the deployment knows its context yet.
    expect(await screen.findAllByText('sconosciuto')).toHaveLength(2)

    fireEvent.click(screen.getByRole('button', { name: 'Modifica' }))
    const field = (await screen.findByLabelText(/Contesto predefinito del server/)) as HTMLInputElement
    expect(field.value).toBe('')
    fireEvent.click(screen.getByRole('button', { name: 'Leggi dal server' }))
    await waitFor(() => expect(field.value).toBe('262144'))
    expect(screen.getByText(/lo mostra qwen4:35b-a3b-q4_K_M, caricato/)).toBeTruthy()

    fireEvent.click(screen.getByRole('button', { name: 'Salva' }))
    await waitFor(() => expect(calls.some((c) => c.method === 'PATCH')).toBe(true))
    expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ default_context_window: 262144 })
  })
})

describe('capability tests', () => {
  const OLLAMA = {
    id: 'prv_0000000001',
    created_at: '2026-12-15T08:00:00Z',
    updated_at: '2026-12-15T08:00:00Z',
    organization_id: 'org_0000000001',
    name: 'Ollama',
    family: 'ollama',
    base_url: 'http://127.0.0.1:11434',
    on_premises: true,
    credential: { configured: false },
    timeouts: { connect_ms: 2000, first_byte_ms: 120000, stream_idle_ms: 300000, total_ms: 900000 },
    enabled: true,
    health: { status: 'unknown' },
    traffic: { via: 'direct', address: 'http://127.0.0.1:11434' },
    capability_defaults: { chat: true, tools: true },
    default_context_window: null,
  }
  const seen = (outcome: string, code: string) => ({
    outcome,
    code,
    test_id: 'ctest_0000000001',
    tested_at: '2026-12-25T09:00:00Z',
    suite_version: '0.1',
    upstream_model: 'qwen4:35b',
    stale: false,
  })
  const CAPS = { chat: true, tools: true, streaming_tools: true, structured_output: true, vision: true, reasoning: false }
  const deployment = (id: string, name: string, extra: object) => ({
    id,
    name,
    upstream_model: name,
    enabled: true,
    remote_execution: false,
    capabilities: CAPS,
    capability_overrides: {},
    observed_capabilities: {},
    revision: 3,
    ...extra,
  })
  const QWEN = deployment('dep_0000000001', 'qwen4:35b', {
    observed_capabilities: {
      tools: seen('passed', 'ok'),
      streaming_tools: seen('passed', 'ok'),
      structured_output: seen('inconclusive', 'timeout'),
      vision: seen('failed', 'wrong_color'),
      reasoning: seen('passed', 'ok'),
    },
  })
  const PRICED = deployment('dep_0000000002', 'gpt-oss:120b-cloud', { remote_execution: true })
  const UNPRICED = deployment('dep_0000000003', 'kimi-k3:cloud', { remote_execution: true })

  it('shows a contradicted capability, applies the outcomes and launches tests within their cost', async () => {
    tokenStore.set(ACCESS, false)
    let ifMatch: string | null = null
    let launched = 0
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/providers/prv_0000000001': () => ({ body: OLLAMA }),
      'GET /organizations/org_0000000001/providers/prv_0000000001/deployments': () => ({
        body: { data: [QWEN, PRICED, UNPRICED], next_cursor: null },
      }),
      'GET /organizations/org_0000000001/providers/prv_0000000001/deployments/dep_0000000001': () => ({
        body: QWEN,
        headers: { ETag: '"3"' },
      }),
      'POST /organizations/org_0000000001/providers/prv_0000000001/deployments/dep_0000000001/observed-capabilities/apply': (req) => {
        ifMatch = req.headers.get('If-Match')
        return { body: QWEN, headers: { 'X-Config-Version': '8' } }
      },
      'GET /organizations/org_0000000001/capability-tests': () => ({
        body: {
          data:
            launched > 0
              ? [{ id: 'ctest_0000000009', deployment_id: 'dep_0000000003', state: 'queued', probes: [], created_at: '2026-12-25T10:00:00Z' }]
              : [],
          next_cursor: null,
        },
      }),
      'POST /organizations/org_0000000001/capability-tests/estimate': () => ({
        body: {
          suite_version: '0.1',
          probes: ['tools', 'streaming_tools', 'structured_output', 'vision', 'reasoning'],
          deployments: [
            { deployment_id: 'dep_0000000001', local: true, estimate: null, confirmation: 'none' },
            { deployment_id: 'dep_0000000002', local: false, estimate: { amount: '0.01324', currency: 'USD' }, confirmation: 'max_cost' },
            { deployment_id: 'dep_0000000003', local: false, estimate: null, confirmation: 'accept_unknown_cost' },
          ],
        },
      }),
      'POST /organizations/org_0000000001/capability-tests': () => {
        launched += 1
        return { status: 202, body: { data: [{ id: `ctest_000000000${launched}`, state: 'queued' }] } }
      },
    })
    await renderApp('/providers/prv_0000000001')

    // The failed image test contradicts what qwen declares: the page says it.
    expect(await screen.findByText('Le prove smentiscono 1 capacità dichiarata: «Applica» la corregge nel deployment.')).toBeTruthy()
    const matrix = screen.getByRole('region', { name: 'Prove di capacità' })
    expect(within(matrix).getByText('Smentita')).toBeTruthy()
    expect(within(matrix).getByText('colore sbagliato')).toBeTruthy()
    expect(within(matrix).getByText('Non conclusiva')).toBeTruthy()
    expect(within(matrix).getByText('In più')).toBeTruthy()
    expect(within(matrix).getAllByText('Mai provato')).toHaveLength(2)

    // «Applica» sends only what changes a declared value, with If-Match.
    fireEvent.click(within(matrix).getByRole('button', { name: 'Applica a qwen4:35b gli esiti che cambiano le capacità' }))
    await waitFor(() => expect(calls.some((c) => c.path.endsWith('/observed-capabilities/apply'))).toBe(true))
    expect(calls.find((c) => c.path.endsWith('/observed-capabilities/apply'))?.body).toEqual({ capabilities: ['vision', 'reasoning'] })
    expect(ifMatch).toBe('"3"')
    // The deployments without outcomes have nothing to apply.
    expect(within(matrix).getAllByRole('button', { name: /^Applica a / })).toHaveLength(1)

    // Three deployments, three costs: free in house, a ceiling, an unknown cost to accept.
    fireEvent.click(within(matrix).getByRole('checkbox', { name: 'Seleziona tutti i deployment' }))
    fireEvent.click(within(matrix).getByRole('button', { name: 'Prova i selezionati' }))
    const dialog = await screen.findByRole('dialog')
    expect(await within(dialog).findByText('In casa: nessun costo')).toBeTruthy()
    expect(within(dialog).getByText(/^Fino a .*0,01324/)).toBeTruthy()
    expect(within(dialog).getByText('Costo sconosciuto: nessun listino in vigore')).toBeTruthy()
    const start = within(dialog).getByRole('button', { name: 'Avvia le prove' }) as HTMLButtonElement
    expect(start.disabled).toBe(true)
    fireEvent.click(within(dialog).getByRole('checkbox', { name: 'Accetto un costo sconosciuto per i deployment senza listino' }))
    await waitFor(() => expect(start.disabled).toBe(false))
    fireEvent.click(start)
    await waitFor(() => expect(launched).toBe(3))
    const bodies = calls.filter((c) => c.method === 'POST' && c.path.endsWith('/capability-tests')).map((c) => c.body)
    const probes = ['tools', 'streaming_tools', 'structured_output', 'vision', 'reasoning']
    expect(bodies).toEqual([
      { deployment_ids: ['dep_0000000001'], probes },
      { deployment_ids: ['dep_0000000002'], probes, max_cost_per_deployment: { amount: '0.01324', currency: 'USD' } },
      { deployment_ids: ['dep_0000000003'], probes, accept_unknown_cost: true },
    ])
    // The queued test shows in its row, and that deployment cannot be picked again.
    expect(await within(matrix).findByText('In coda')).toBeTruthy()
    expect((within(matrix).getByRole('checkbox', { name: 'Seleziona kimi-k3:cloud' }) as HTMLButtonElement).disabled).toBe(true)
  })
})

describe('providers through Bifrost', () => {
  it('lists the vendor models from Bifrost without wiping the capabilities set by hand', async () => {
    tokenStore.set(ACCESS, false)
    const provider = {
      id: 'prv_0000000002',
      created_at: '2026-12-15T08:00:00Z',
      updated_at: '2026-12-15T08:00:00Z',
      organization_id: 'org_0000000001',
      name: 'Anthropic',
      family: 'anthropic',
      base_url: 'https://api.anthropic.com',
      credential: { configured: false },
      timeouts: { connect_ms: 5000, first_byte_ms: 60000, stream_idle_ms: 300000, total_ms: 900000 },
      enabled: true,
      health: { status: 'unknown' },
      traffic: { via: 'bifrost', address: 'http://127.0.0.1:9090' },
      capability_defaults: { chat: true, tools: true, prompt_caching: true },
    }
    const deployment = {
      id: 'dep_0000000002',
      created_at: '2026-12-15T08:00:00Z',
      updated_at: '2026-12-15T08:00:00Z',
      organization_id: 'org_0000000001',
      provider_id: 'prv_0000000002',
      name: 'haiku',
      upstream_model: 'claude-haiku-4-5',
      capabilities: { chat: true, tools: true, reasoning: true },
      capability_overrides: { reasoning: true, max_output_tokens: 64000 },
      enabled: true,
    }
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/providers/prv_0000000002': () => ({ body: provider, headers: { etag: '"1"' } }),
      'GET /organizations/org_0000000001/providers/prv_0000000002/deployments': () => ({
        body: { data: [deployment], next_cursor: null },
      }),
      'GET /organizations/org_0000000001/providers/prv_0000000002/deployments/dep_0000000002': () => ({
        body: deployment,
        headers: { etag: '"3"' },
      }),
      'POST /organizations/org_0000000001/providers/prv_0000000002/test': () => ({
        body: {
          ok: true,
          models: ['claude-haiku-5-5'],
          catalog: [{ id: 'claude-haiku-5-5', capabilities: { context_window: 1000000, max_output_tokens: 128000 } }],
          tested_from: { kind: 'node', node_id: 'node_0000000002', node_name: 'nuovo' },
        },
      }),
      'PATCH /organizations/org_0000000001/providers/prv_0000000002/deployments/dep_0000000002': (_req, body) => ({
        body: { ...deployment, ...(body as object) },
        headers: { etag: '"4"', 'x-gateway-config-version': '9' },
      }),
    })
    await renderApp('/providers/prv_0000000002')
    expect(await screen.findByText('via Bifrost')).toBeTruthy()
    // Without a credential the nodes depend on the keys stored in Bifrost.
    expect(screen.getByText(/Questo provider non ha una credenziale/)).toBeTruthy()
    fireEvent.pointerDown(await screen.findByRole('button', { name: 'Azioni per haiku' }), { button: 0, ctrlKey: false })
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Modifica' }))

    const choice = await screen.findByLabelText('Modelli trovati: 1')
    // The installation admin sees which node ran the test (ADR-0035).
    expect(screen.getByText('Prova fatta dal nodo nuovo, con la sua rete.')).toBeTruthy()
    fireEvent.change(choice, { target: { value: 'claude-haiku-5-5' } })
    expect((screen.getByLabelText('Ragionamento') as HTMLSelectElement).value).toBe('yes')
    fireEvent.click(screen.getByRole('button', { name: 'Salva' }))
    await waitFor(() => expect(calls.some((c) => c.method === 'PATCH')).toBe(true))
    const patch = calls.find((c) => c.method === 'PATCH')
    expect(patch?.body).toEqual({
      name: 'haiku',
      upstream_model: 'claude-haiku-5-5',
      enabled: true,
      capabilities: { reasoning: true, context_window: 1000000, max_output_tokens: 128000 },
    })
  })

  it('masks a saved credential and says when Bifrost does not use it', async () => {
    tokenStore.set(ACCESS, false)
    const provider = {
      id: 'prv_0000000003',
      created_at: '2026-12-17T08:00:00Z',
      updated_at: '2026-12-17T08:00:00Z',
      organization_id: 'org_0000000001',
      name: 'Anthropic',
      family: 'anthropic',
      base_url: 'https://api.anthropic.com',
      credential: { configured: true, last_four: 'KAAA' },
      timeouts: { connect_ms: 5000, first_byte_ms: 60000, stream_idle_ms: 300000, total_ms: 900000 },
      enabled: true,
      health: { status: 'unknown' },
      traffic: { via: 'bifrost', address: 'http://127.0.0.1:9090' },
      capability_defaults: { chat: true },
    }
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/providers/prv_0000000003': () => ({ body: provider, headers: { etag: '"1"' } }),
      'GET /organizations/org_0000000001/providers/prv_0000000003/deployments': () => ({
        body: { data: [], next_cursor: null },
      }),
      'POST /organizations/org_0000000001/providers/prv_0000000003/test': () => ({
        body: { ok: false, error: { code: 'direct_keys_disabled', message: 'x' } },
      }),
    })
    await renderApp('/providers/prv_0000000003')
    fireEvent.click(await screen.findByRole('button', { name: 'Modifica' }))
    const credential = (await screen.findByLabelText(/Credenziale/)) as HTMLInputElement
    expect(credential.value).toBe('')
    expect(credential.placeholder).toBe('••••••••KAAA')
    fireEvent.change(screen.getByLabelText(/URL base/), { target: { value: 'https://example.com' } })
    // A new address needs the credential again: no mask.
    expect(credential.placeholder).toBe('')
    fireEvent.click(screen.getByRole('button', { name: 'Annulla' }))

    fireEvent.click((await screen.findAllByRole('button', { name: /Aggiungi deployment/ }))[0])
    expect(await screen.findByText(/accendi le chiavi dirette in Bifrost/)).toBeTruthy()
  })

  it('says it was a node that did not reach Bifrost, without naming it to an organization admin', async () => {
    tokenStore.set(ACCESS, false)
    const provider = {
      id: 'prv_0000000004',
      created_at: '2026-12-18T08:00:00Z',
      updated_at: '2026-12-18T08:00:00Z',
      organization_id: 'org_0000000001',
      name: 'OpenAI',
      family: 'openai',
      base_url: 'https://api.openai.com/v1',
      credential: { configured: true, last_four: 'AAAA' },
      timeouts: { connect_ms: 5000, first_byte_ms: 60000, stream_idle_ms: 300000, total_ms: 900000 },
      enabled: true,
      health: { status: 'unknown' },
      traffic: { via: 'bifrost', address: 'http://127.0.0.1:9090' },
      capability_defaults: { chat: true },
    }
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/providers/prv_0000000004': () => ({ body: provider, headers: { etag: '"1"' } }),
      'GET /organizations/org_0000000001/providers/prv_0000000004/deployments': () => ({
        body: { data: [], next_cursor: null },
      }),
      'POST /organizations/org_0000000001/providers/prv_0000000004/test': () => ({
        body: { ok: false, error: { code: 'unreachable', message: 'x' }, tested_from: { kind: 'node' } },
      }),
    })
    await renderApp('/providers/prv_0000000004')
    fireEvent.click((await screen.findAllByRole('button', { name: /Aggiungi deployment/ }))[0])
    expect(await screen.findByText(/Il nodo che ha fatto la prova non raggiunge il suo Bifrost/)).toBeTruthy()
    expect(screen.getByText('Prova fatta da un nodo, con la sua rete.')).toBeTruthy()
    expect(screen.queryByText(/GATEWAY_BIFROST_URL/)).toBeNull()
  })
})

describe('nodes', () => {
  it('marks the nodes that cannot read the provider credentials', async () => {
    tokenStore.set(ACCESS, false)
    const node = (id: string, name: string, reads: boolean) => ({
      id,
      created_at: '2026-12-15T08:00:00Z',
      updated_at: '2026-12-15T08:00:00Z',
      name,
      prefix: 'lgw_node_ab12',
      revoked: false,
      last_seen_at: null,
      applied_snapshot_version: 3,
      reads_credentials: reads,
    })
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /installation/settings': () => ({ body: { egress_allowlist: [] }, headers: { etag: '"1"' } }),
      'GET /installation/nodes': () => ({
        body: { data: [node('node_0000000001', 'vecchio', false), node('node_0000000002', 'nuovo', true)], next_cursor: null },
      }),
    })
    await renderApp('/settings')
    const old = await screen.findByText('Da registrare di nuovo')
    expect(old.closest('tr')?.textContent).toContain('vecchio')
    expect(screen.getAllByText('Da registrare di nuovo')).toHaveLength(1)
  })
})

describe('usage', () => {
  it('counts the translated requests next to the total and per model', async () => {
    const bucket = (model: string, requests: number, translated: number) => ({
      start: '2026-12-01T00:00:00Z',
      end: '2026-12-15T00:00:00Z',
      group: { model },
      requests,
      errors: 0,
      translated_requests: translated,
      input_tokens: 100,
      cached_input_tokens: 0,
      cache_write_tokens: 0,
      output_tokens: 20,
      reasoning_tokens: 0,
      estimated: false,
      cost: { amount: '0.01', currency: 'EUR' },
    })
    tokenStore.set(ACCESS, false)
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      ...ORG_READS,
      'GET /organizations/org_0000000001/projects': () => ({ body: { data: [], next_cursor: null } }),
      'GET /usage': (req) => ({
        body: {
          from: '2026-12-01T00:00:00Z',
          to: '2026-12-15T00:00:00Z',
          granularity: new URL(req.url).searchParams.get('granularity'),
          buckets: [bucket('local-chat', 5, 3), bucket('claude-haiku', 2, 0)],
        },
      }),
    })
    await renderApp('/usage')

    // Footer of the «Richieste» card: 3 of the 7 requests were translated.
    expect(await screen.findByText('di cui 3 tradotte da un altro dialetto')).toBeTruthy()
    // Table by model: the «Tradotte» column comes after requests and errors.
    const headers = screen.getAllByRole('columnheader').map((h) => h.textContent)
    const column = headers.indexOf('Tradotte')
    expect(headers.slice(1, column + 1)).toEqual(['Richieste', 'Errori', 'Tradotte'])
    const cells = (name: RegExp) => within(screen.getByRole('row', { name })).getAllByRole('cell').map((c) => c.textContent)
    expect(cells(/local-chat/)[column]).toBe('3')
    expect(cells(/claude-haiku/)[column]).toBe('0')
  })
})

describe('endpoints and documentation', () => {
  const routes = (gatewayUrl: string | null, me: unknown = ME) => ({
    'GET /setup': () => ({ body: { required: false } }),
    'GET /me': () => ({ body: me }),
    ...ORG_READS,
    'GET /installation/client-access': () => ({ body: { gateway_url: gatewayUrl } }),
  })

  it('lists the endpoints by use case, each with its full URL to copy', async () => {
    tokenStore.set(ACCESS, false)
    const writeText = vi.fn(async () => {})
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    mockAdminApi(routes('https://llm.example.com/gw'))
    await renderApp('/endpoints')
    const anthropic = (await screen.findByRole('heading', { name: 'Claude Code e SDK Anthropic' })).closest('[data-slot="card"]') as HTMLElement
    // Claude Code takes the URL without /v1, every endpoint is written out in full.
    expect(within(anthropic).getByText('https://llm.example.com/gw')).toBeTruthy()
    expect(within(anthropic).getByText('https://llm.example.com/gw/v1/messages')).toBeTruthy()
    expect(within(anthropic).getByText('https://llm.example.com/gw/v1/messages/count_tokens')).toBeTruthy()
    expect(screen.getByText('https://llm.example.com/gw/v1/models/{model}')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: "Copia l'URL di POST /v1/responses" }))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('https://llm.example.com/gw/v1/responses'))
    expect(screen.getByRole('link', { name: 'Codex' }).getAttribute('href')).toBe('/docs/codex')
    expect(screen.getByRole('link', { name: 'Documentazione' }).getAttribute('href')).toBe('/docs')
    Reflect.deleteProperty(navigator, 'clipboard')
  })

  it('says whom to ask while the gateway URL is not set', async () => {
    tokenStore.set(ACCESS, false)
    mockAdminApi(routes(null, { ...ME, installation_admin: false }))
    await renderApp('/endpoints')
    expect(await screen.findByText('URL del gateway non impostato')).toBeTruthy()
    expect(screen.getByText("Chiedi all'amministratore dell'installazione di impostarlo.")).toBeTruthy()
    expect(screen.getByText('<URL-del-gateway>/v1/messages')).toBeTruthy()
    expect(screen.queryByRole('link', { name: 'Installazione' })).toBeNull()
  })

  it('saves the gateway URL with the other installation settings', async () => {
    tokenStore.set(ACCESS, false)
    const egress = [{ cidr_or_host: '10.0.0.0/8' }]
    const { calls } = mockAdminApi({
      ...routes(null),
      'GET /installation/settings': () => ({ body: { egress_allowlist: egress }, headers: { etag: '"1"' } }),
      'GET /installation/nodes': () => ({ body: { data: [], next_cursor: null } }),
      'PUT /installation/settings': (_req, body) => ({ body, headers: { etag: '"2"' } }),
    })
    await renderApp('/settings')
    const input = await screen.findByLabelText('URL')
    fireEvent.change(input, { target: { value: ' https://llm.example.com ' } })
    fireEvent.click(within(input.closest('form') as HTMLElement).getByRole('button', { name: 'Salva' }))
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'PUT')?.body).toEqual({ egress_allowlist: egress, gateway_url: 'https://llm.example.com' }),
    )
  })

  it('saves the trusted proxies and the header they write, and shows the line refused', async () => {
    tokenStore.set(ACCESS, false)
    const egress = [{ cidr_or_host: '10.0.0.0/8' }]
    let attempt = 0
    const { calls } = mockAdminApi({
      ...routes(null),
      'GET /installation/settings': () => ({ body: { egress_allowlist: egress }, headers: { etag: '"1"' } }),
      'GET /installation/nodes': () => ({ body: { data: [], next_cursor: null } }),
      'PUT /installation/settings': (_req, body) =>
        ++attempt === 1
          ? {
              status: 422,
              body: {
                type: 'about:blank',
                title: 'Unprocessable Entity',
                status: 422,
                code: 'trusted_proxy_too_wide',
                detail: 'A trusted proxy network cannot cover every address.',
                errors: [{ pointer: '/trusted_proxies/1', message: 'prefix length 0' }],
              },
            }
          : { body, headers: { etag: '"2"' } },
    })
    await renderApp('/settings')
    const networks = await screen.findByLabelText('Proxy fidati')
    const header = screen.getByLabelText("Intestazione con l'indirizzo del client") as HTMLSelectElement
    expect(header.value).toBe('x-forwarded-for')
    const save = within(networks.closest('form') as HTMLElement).getByRole('button', { name: 'Salva' })
    fireEvent.change(networks, { target: { value: '10.0.0.0/8\n0.0.0.0/0\n' } })
    fireEvent.click(save)
    expect(await screen.findByText('prefix length 0')).toBeTruthy()
    fireEvent.change(networks, { target: { value: ' 10.0.0.0/8 \n\n127.0.0.1/32' } })
    fireEvent.change(header, { target: { value: 'forwarded' } })
    fireEvent.click(save)
    await waitFor(() => expect(calls.filter((c) => c.method === 'PUT')).toHaveLength(2))
    // The other cards' fields travel unchanged; blank lines are dropped.
    expect(calls.filter((c) => c.method === 'PUT')[1].body).toEqual({
      egress_allowlist: egress,
      trusted_proxies: ['10.0.0.0/8', '127.0.0.1/32'],
      client_address_header: 'forwarded',
    })
  })

  it('asks before shortening the ledger retention and saves it with the other settings', async () => {
    tokenStore.set(ACCESS, false)
    const egress = [{ cidr_or_host: '10.0.0.0/8' }]
    const { calls } = mockAdminApi({
      ...routes(null),
      'GET /installation/settings': () => ({ body: { egress_allowlist: egress }, headers: { etag: '"1"' } }),
      'GET /installation/nodes': () => ({ body: { data: [], next_cursor: null } }),
      'PUT /installation/settings': (_req, body) => ({ body, headers: { etag: '"2"' } }),
    })
    await renderApp('/settings')
    const months = (await screen.findByLabelText('Mesi')) as HTMLInputElement
    // Absent from the settings: the default.
    expect(months.value).toBe('13')
    const save = within(months.closest('form') as HTMLElement).getByRole('button', { name: 'Salva' })
    // Longer: saved at once.
    fireEvent.change(months, { target: { value: '24' } })
    fireEvent.click(save)
    await waitFor(() => expect(calls.filter((c) => c.method === 'PUT')).toHaveLength(1))
    expect(calls.find((c) => c.method === 'PUT')?.body).toEqual({ egress_allowlist: egress, ledger_retention_months: 24 })
    // Shorter than what is saved: nothing leaves without a confirmation.
    fireEvent.change(months, { target: { value: '6' } })
    fireEvent.click(save)
    const dialog = await screen.findByRole('alertdialog')
    expect(dialog.textContent).toContain('più vecchi di 6 mesi')
    fireEvent.click(within(dialog).getByRole('button', { name: 'Annulla' }))
    expect(calls.filter((c) => c.method === 'PUT')).toHaveLength(1)
    fireEvent.click(save)
    fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Riduci' }))
    await waitFor(() => expect(calls.filter((c) => c.method === 'PUT')).toHaveLength(2))
    expect(calls.filter((c) => c.method === 'PUT')[1].body).toEqual({ egress_allowlist: egress, ledger_retention_months: 6 })
  })

  it('fills the guides with the gateway URL and moves between them without a reload', async () => {
    tokenStore.set(ACCESS, false)
    vi.stubGlobal('scrollTo', vi.fn())
    mockAdminApi(routes('https://llm.example.com'))
    await renderApp('/docs')
    expect(await screen.findByRole('heading', { level: 1, name: 'Introduzione' })).toBeTruthy()
    fireEvent.click(within(screen.getByRole('article')).getByRole('link', { name: 'Codex' }))
    expect(await screen.findByRole('heading', { level: 1, name: 'Codex' })).toBeTruthy()
    expect(screen.getByText(/base_url = "https:\/\/llm\.example\.com\/v1"/)).toBeTruthy()
    // The alerts speak the reader's language; every example has its copy button.
    expect(screen.getByText('Suggerimento')).toBeTruthy()
    expect(screen.getAllByRole('button', { name: 'Copia il codice' }).length).toBeGreaterThan(1)
  })

  it('shows a placeholder in the guides while the gateway URL is not set', async () => {
    tokenStore.set(ACCESS, false)
    mockAdminApi(routes(null))
    await renderApp('/docs/claude-code')
    expect(await screen.findByText('Negli esempi compare <URL-del-gateway> al suo posto.')).toBeTruthy()
    expect(screen.getByText(/ANTHROPIC_BASE_URL=<URL-del-gateway> /)).toBeTruthy()
  })

  it('does not know a guide that does not exist', async () => {
    tokenStore.set(ACCESS, false)
    mockAdminApi(routes(null))
    await renderApp('/docs/nope')
    expect(await screen.findByText('Pagina non trovata')).toBeTruthy()
  })
})
