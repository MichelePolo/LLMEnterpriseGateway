import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { reasonHeader } from '@/api/client'
import { tokenStore } from '@/auth/token-store'
import { ME, mockAdminApi, problem, renderApp } from './helpers'

const ORG = '/organizations/org_0000000001'
const version = (n: number, rest: object = {}) => ({
  organization_id: 'org_0000000001',
  version: n,
  created_at: `2027-01-01T10:0${n % 10}:00Z`,
  author: { type: 'user', id: 'usr_1', email: 'admin@example.com' },
  has_content: true,
  changes: [{ action: 'updated', resource_type: 'logical_model', resource_id: 'mdl_1' }],
  ...rest,
})
const VERSIONS = [
  version(12),
  version(11, { rolled_back_from: 9, reason: 'la rotta era già rotta' }),
  version(10),
  version(9, { has_content: false }),
]
const change = (action: string, resource_type: string, name: string, fields: object[] = []) => ({
  action,
  resource_type,
  resource_id: `id_${name}`,
  name,
  fields,
})
const PLAN = {
  dry_run: true,
  valid: true,
  from_version: 10,
  current_version: 12,
  new_version: null,
  problems: [],
  changes: [change('updated', 'logical_model', 'smart', [{ field: '/route/strategy', before: 'fallback', after: 'weighted' }])],
  protections: [change('deleted', 'access_policy', 'solo-eu', [{ field: '/enabled', before: true, after: null }])],
  disabled: [{ resource_type: 'provider', resource_id: 'prv_1', name: 'nuovo', reason: 'created_later' }],
  detached_credentials: [{ resource_type: 'mcp_server', resource_id: 'mcp_1', name: 'docs' }],
  unroutable_models: [{ resource_type: 'logical_model', resource_id: 'mdl_2', name: 'orfano' }],
  not_restored: [
    change('updated', 'identity_provider', 'sso', [{ field: '/enabled', before: false, after: true }]),
    change('deleted', 'provider', 'nuovo', [{ field: '/enabled', before: false, after: null }]),
  ],
  changed_keys: [{ id: 'key_1', name: 'ci', project_id: 'prj_1', status: 'revoked', last_version: 11 }],
  changed_keys_total: 3,
}

/** Renders a page; `seen` are the requests whose query and headers a test looks at. */
async function open(path: string, routes: Parameters<typeof mockAdminApi>[0] = {}, me: unknown = ME, document: object = { resources: {} }) {
  tokenStore.set('test', false)
  const seen: Request[] = []
  const record = Object.fromEntries(
    Object.entries(routes).map(([k, h]) => [k, (req: Request, body: unknown) => (seen.push(req), h(req, body))]),
  )
  mockAdminApi({
    'GET /setup': () => ({ body: { required: false } }),
    'GET /me': () => ({ body: me }),
    [`GET ${ORG}/config/versions`]: () => ({ body: { data: VERSIONS, next_cursor: null } }),
    [`GET ${ORG}/config/export`]: () => ({ body: document }),
    ...record,
  })
  await renderApp(path)
  return seen
}
const query = (r: Request) => new URL(r.url).searchParams
const rollbackTo = (n: number) => `POST ${ORG}/config/versions/${n}/rollback`
const submit = () => screen.queryByRole('button', { name: 'Torna alla versione 10' })

afterEach(() => {
  cleanup()
  tokenStore.clear()
  vi.unstubAllGlobals()
})

describe('versions', () => {
  it('lists them, and offers nothing for one without content', async () => {
    await open('/versions')
    const row = async (n: string) => (await screen.findByText(n, { selector: 'td span' }, { timeout: 3000 })).closest('tr')!
    const names = async (n: string) =>
      [...within(await row(n)).queryAllByRole('button'), ...within(await row(n)).queryAllByRole('link')].map((b) => b.getAttribute('aria-label'))
    expect((await row('12')).textContent).toContain('Attuale')
    expect(await names('12')).toEqual(['Che cosa è cambiato nella versione 12', 'Scarica la versione 12 in JSON'])
    expect((await row('11')).textContent).toContain('Ritorno alla versione 9')
    expect((await row('11')).textContent).toContain('la rotta era già rotta')
    expect(await names('11')).toContain('Torna alla versione 11')
    // The one before has no content: nothing to compare with.
    expect(await names('10')).toEqual(['Scarica la versione 10 in JSON', 'Torna alla versione 10'])
    expect(await names('9')).toEqual([])
    expect((await row('9')).textContent).toContain('Solo in elenco')
  })

  it('compares two versions, field by field', async () => {
    const diff = {
      from_version: 11,
      to_version: 12,
      patch: [],
      changes: [
        change('updated', 'logical_model', 'smart', [
          { field: '/route/targets', before: [{ weight: 1, id: 'dep_1' }], after: [{ weight: 2, id: 'dep_1' }] },
          { field: '/description', before: null, after: 'nuova\u202E' },
        ]),
      ],
    }
    const seen = await open('/versions', {
      [`GET ${ORG}/config/versions/12/diff`]: () => ({ body: diff }),
    }, ME, { resources: { deployments: { dep_1: { name: 'veloce' }, dep_2: { name: 'altro' } } } })
    fireEvent.click(await screen.findByRole('button', { name: 'Che cosa è cambiato nella versione 12' }, { timeout: 3000 }))
    expect(document.activeElement?.textContent).toBe('Confronta due versioni')
    const result = await screen.findByRole('region', { name: 'Differenze dalla versione 11 alla 12' })
    await within(result).findByText('1 risorsa cambiata dalla versione 11 alla 12.')
    expect(query(seen[0]).get('against')).toBe('11')
    const targets = within(result).getByText('/route/targets').parentElement!
    expect(targets.textContent).toContain('prima: −     "weight": 1')
    expect(targets.textContent).toContain('dopo: +     "weight": 2')
    // An id says nothing to a reader: its name is next to it, and only its own.
    await waitFor(() => expect(targets.textContent).toContain('dep_1: veloce'))
    expect(targets.textContent).not.toContain('altro')
    // A field that was not there has no line of its own before; hidden characters are seen.
    const description = within(result).getByText('/description').parentElement!
    expect(description.querySelectorAll('pre > span')).toHaveLength(1)
    expect(description.textContent).toContain('nuova\\u{202E}')
    // The selects follow, and ask for the other pair.
    fireEvent.change(screen.getByLabelText('Dalla versione'), { target: { value: '10' } })
    await waitFor(() => expect(seen.map((r) => query(r).get('against'))).toEqual(['11', '10']))
  })

  it('shows the plan and goes back only after the protections were read', async () => {
    const seen = await open('/versions/10/rollback', {
      [rollbackTo(10)]: (req) =>
        query(req).get('dry_run') === 'false'
          ? { status: 201, body: { ...PLAN, dry_run: false, new_version: 13 }, headers: { 'x-gateway-config-version': '13' } }
          : { body: PLAN },
      [`GET ${ORG}/config/versions/13/diff`]: () => ({ body: { from_version: 12, to_version: 13, patch: [], changes: [] } }),
    })
    const section = async (title: string) =>
      (await screen.findByRole('heading', { name: title }, { timeout: 3000 })).closest('[data-slot=card]')!.textContent
    expect(await section('Cambiano le protezioni')).toContain('solo-eu')
    const after = await section('Da sistemare dopo')
    for (const text of ['nuovo', 'Nato dopo quella versione', 'docs', 'viene tolta', 'orfano', 'falliranno']) expect(after).toContain(text)
    expect(await section('Che cosa cambia')).toContain('weighted')
    const stays = await section('Che cosa resta diverso')
    expect(stays).toContain('resta così: − false')
    expect(stays).toContain('nella versione 10: + true')
    // Nothing is modified there: it must not read like an action.
    expect(stays).toContain('providernuovonon c\'era nella versione 10')
    for (const action of ['Modifica', 'Eliminazione']) expect(stays).not.toContain(action)
    const keys = await section('Chiavi cambiate da allora')
    expect(keys).toContain('ci')
    expect(keys).toContain('Revocata')
    expect(keys).toContain('e altre 2')

    expect(submit()).toHaveProperty('disabled', true)
    fireEvent.change(screen.getByLabelText(/^Motivo/), { target: { value: ' rotta già rotta ' } })
    fireEvent.click(screen.getByRole('checkbox', { name: 'Ho visto che cambia una protezione' }))
    expect(seen.filter((r) => r.method === 'POST')).toHaveLength(1)
    fireEvent.click(submit()!)
    // Then what changed, and the plan is not run again.
    await screen.findByText('Nessuna differenza: le due versioni dicono la stessa cosa.')
    expect(document.activeElement?.textContent).toBe('Confronta due versioni')
    const [dry, real, ...more] = seen.filter((r) => r.method === 'POST')
    expect(more).toEqual([])
    expect(query(dry).get('dry_run')).toBe('true')
    expect(query(real).get('dry_run')).toBe('false')
    expect(real.headers.get('if-match')).toBe('"12"')
    const sent = Uint8Array.from(real.headers.get('x-gateway-change-reason')!, (c) => c.charCodeAt(0))
    expect(new TextDecoder().decode(sent)).toBe('rotta già rotta')
    expect(query(seen.at(-1)!).get('against')).toBe('12')
  })

  it('offers no way to confirm a plan with a problem, or with nothing to do', async () => {
    const empty = { ...PLAN, changes: [], protections: [], disabled: [], detached_credentials: [], unroutable_models: [], not_restored: [] }
    const problems = [
      { resource_type: 'provider', resource_id: 'prv_1', name: 'interno', code: 'egress_denied', detail: 'English' },
      { resource_type: 'logical_model', resource_id: 'mdl_1', name: 'x', code: 'some_new_code', detail: 'Told by the server.' },
    ]
    await open('/versions/10/rollback', { [rollbackTo(10)]: () => ({ body: { ...PLAN, valid: false, problems } }) })
    const alert = await screen.findByRole('alert', {}, { timeout: 3000 })
    expect(alert.textContent).toContain('provider interno: La destinazione non è consentita')
    expect(alert.textContent).toContain('modello logico x: Told by the server.')
    expect(submit()).toBeNull()
    cleanup()
    await open('/versions/10/rollback', { [rollbackTo(10)]: () => ({ body: empty }) })
    expect(await screen.findByText("Non c'è niente da cambiare", {}, { timeout: 3000 })).toBeTruthy()
    expect(submit()).toBeNull()
  })

  it('asks to read the plan again when someone saved in the meantime', async () => {
    let current = 12
    const seen = await open('/versions/10/rollback', {
      [rollbackTo(10)]: (req) => {
        if (query(req).get('dry_run') === 'false') {
          current = 13
          return problem(412, 'stale_etag')
        }
        return { body: { ...PLAN, current_version: current } }
      },
    })
    fireEvent.click(await screen.findByRole('checkbox', {}, { timeout: 3000 }))
    fireEvent.click(submit()!)
    expect((await screen.findByRole('alert')).textContent).toContain('Qualcun altro')
    await waitFor(() => expect(screen.getByRole('checkbox').getAttribute('aria-checked')).toBe('false'))
    fireEvent.click(screen.getByRole('checkbox'))
    fireEvent.click(submit()!)
    await waitFor(() => expect(seen.map((r) => r.headers.get('if-match'))).toContain('"13"'))
  })

  it('is for organization administrators', async () => {
    const auditor = { ...ME, installation_admin: false, organizations: [{ ...ME.organizations[0], roles: ['auditor'], projects: [] }] }
    for (const path of ['/versions', '/versions/10/rollback']) {
      const seen = await open(path, { [rollbackTo(10)]: () => ({ body: PLAN }) }, auditor)
      expect(await screen.findByText('Riservato agli amministratori', {}, { timeout: 3000 })).toBeTruthy()
      expect(screen.queryByRole('link', { name: 'Versioni' })).toBeNull()
      expect(seen).toEqual([])
      cleanup()
    }
  })

  it('sends a reason as the bytes of its UTF-8 text', () => {
    expect(reasonHeader('  ')).toEqual({})
    expect(reasonHeader('è 日')).toEqual({ 'x-gateway-change-reason': '\u00C3\u00A8 \u00E6\u0097\u00A5' })
    expect(() => new Headers(reasonHeader('è 日'))).not.toThrow()
  })
})
