import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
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
    fireEvent.click(await screen.findByRole('button', { name: 'Accedi con un token di accesso' }))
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
    expect(await screen.findByLabelText('Email')).toBeTruthy()
    expect(tokenStore.get()).toBeNull()
  })

  it('starts the OIDC login from the email and sends the browser to the provider', async () => {
    const go = vi.spyOn(browser, 'go').mockImplementation(() => {})
    const { calls } = mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => problem(401, 'unauthorized'),
      'POST /auth/login': (_req, body) =>
        (body as { identity_provider_id?: string }).identity_provider_id
          ? { body: { authorization_url: 'https://accounts.google.com/o/oauth2/v2/auth?x=1', identity_providers: [] } }
          : {
              body: {
                authorization_url: null,
                identity_providers: [
                  { id: 'idp_1', display_name: 'Google', kind: 'google' },
                  { id: 'idp_2', display_name: 'Keycloak', kind: 'oidc' },
                ],
              },
            },
    })
    await renderApp('/keys')
    fireEvent.change(await screen.findByLabelText('Email'), { target: { value: 'dev@example.com' } })
    fireEvent.click(screen.getByRole('button', { name: 'Continua' }))
    // Two providers for the domain: the person chooses.
    fireEvent.click(await screen.findByRole('button', { name: 'Continua con Google' }))
    await waitFor(() => expect(go).toHaveBeenCalledWith('https://accounts.google.com/o/oauth2/v2/auth?x=1'))
    const posts = calls.filter((c) => c.path === '/auth/login')
    expect(posts[0]?.body).toEqual({ email: 'dev@example.com', return_to: '/keys' })
    expect(posts[1]?.body).toEqual({ email: 'dev@example.com', return_to: '/keys', identity_provider_id: 'idp_1' })
    expect(posts.every((c) => c.csrf === '1')).toBe(true)
  })

  it('explains a refused OIDC login', async () => {
    mockAdminApi({ 'GET /setup': () => ({ body: { required: false } }), 'GET /me': () => problem(401, 'unauthorized') })
    await renderApp('/login?error=not_a_member')
    expect(await screen.findByText("Non sei membro dell'organizzazione. Chiedi un invito a un amministratore.")).toBeTruthy()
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
    expect(await screen.findByLabelText('Email')).toBeTruthy()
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
