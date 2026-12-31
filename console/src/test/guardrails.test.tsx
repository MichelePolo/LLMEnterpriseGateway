import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type { Schemas } from '@/api/client'
import { tokenStore } from '@/auth/token-store'
import { toRow, toRule } from '@/pages/limits/guardrails'
import { ME, mockAdminApi, renderApp } from './helpers'

const ORG = ME.organizations[0].organization_id
const RULES: Schemas['GuardrailRule'][] = [
  { name: 'iban-in-casa', check: { type: 'detectors', detectors: ['iban', 'card'] }, on: ['request'], action: 'local' },
  { name: 'aurora', check: { type: 'pattern', pattern: '(?i)progetto aurora' }, on: ['request', 'response'], action: 'block' },
  { name: 'niente-bash', check: { type: 'tools', deny: ['Bash', 'mcp__github__*'] }, on: ['response'], action: 'block' },
  { name: 'solo-lettura', check: { type: 'tools', allow: ['Read'] }, on: ['response'], action: 'flag' },
]

afterEach(() => {
  cleanup()
  tokenStore.clear()
  vi.unstubAllGlobals()
})

/** The page of an organization with `rules`; `put` answers the save. */
async function openDialog(put: (body: unknown) => { status?: number; body?: unknown }) {
  tokenStore.set('test', false)
  const matches: (string | null)[] = []
  const stamps = { created_at: '2026-12-13T08:00:00Z', updated_at: '2026-12-13T08:00:00Z' }
  const org = { id: ORG, name: 'default', slug: 'default', status: 'active', settings: { currency: 'USD' }, ...stamps }
  const { calls } = mockAdminApi({
    'GET /setup': () => ({ body: { required: false } }),
    'GET /me': () => ({ body: ME }),
    'GET /organizations': () => ({ body: { data: [org], next_cursor: null } }),
    [`GET /organizations/${ORG}`]: () => ({ body: org, headers: { ETag: '"1"' } }),
    [`GET /organizations/${ORG}/projects`]: () => ({ body: { data: [], next_cursor: null } }),
    [`GET /organizations/${ORG}/limits`]: () => ({ body: {} }),
    [`GET /organizations/${ORG}/logging-policy`]: () => ({ body: {} }),
    [`GET /organizations/${ORG}/guardrails`]: () => ({ body: { rules: [RULES[0]], inherited: [] }, headers: { ETag: '"7"' } }),
    [`PUT /organizations/${ORG}/guardrails`]: (req, body) => {
      matches.push(req.headers.get('If-Match'))
      return put(body)
    },
  })
  await renderApp('/organizations')
  await screen.findByText('iban-in-casa', {}, { timeout: 3000 })
  fireEvent.click(screen.getByRole('button', { name: 'Guardrail' }))
  const dialog = within(await screen.findByRole('dialog'))
  await dialog.findByDisplayValue('iban-in-casa')
  return { dialog, calls, matches }
}

describe('guardrails', () => {
  it('gives back every kind of rule as it was', () => {
    expect(RULES.map((r, i) => toRule(toRow(r, i)))).toEqual(RULES)
  })

  it('edits the rules of a level and saves them all', async () => {
    const { dialog, calls, matches } = await openDialog((body) => ({ body: { ...(body as object), inherited: [] } }))
    // Kept on premises: only the request, and nobody can choose otherwise.
    expect(dialog.getByLabelText<HTMLButtonElement>('risposta').disabled).toBe(true)

    fireEvent.click(dialog.getByRole('button', { name: 'Aggiungi una regola' }))
    const rule = within(dialog.getByRole('group', { name: 'Regola 2' }))
    fireEvent.change(rule.getByLabelText('Nome'), { target: { value: 'niente-bash' } })
    fireEvent.change(rule.getByLabelText('Che cosa cerca'), { target: { value: 'deny' } })
    fireEvent.change(rule.getByLabelText('Strumenti vietati'), { target: { value: 'Bash\nmcp__github__*\n\nBash' } })
    fireEvent.change(rule.getByLabelText('Se trova'), { target: { value: 'block' } })
    fireEvent.click(rule.getByLabelText('richiesta'))
    fireEvent.click(rule.getByLabelText('risposta'))
    fireEvent.click(dialog.getByRole('button', { name: 'Salva' }))

    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    expect(calls.find((c) => c.method === 'PUT')?.body).toEqual({ rules: [RULES[0], RULES[2]] })
    expect(matches).toEqual(['"7"'])
  })

  it('shows an error next to its rule, until something changes', async () => {
    const message = 'the pattern does not compile'
    const { dialog } = await openDialog(() => ({
      status: 422,
      body: { type: 'about:blank', title: 'x', status: 422, code: 'guardrail_invalid', errors: [{ pointer: '/rules/1/check/pattern', message }] },
    }))
    fireEvent.click(dialog.getByRole('button', { name: 'Aggiungi una regola' }))
    const rule = within(dialog.getByRole('group', { name: 'Regola 2' }))
    fireEvent.change(rule.getByLabelText('Nome'), { target: { value: 'rotta' } })
    fireEvent.change(rule.getByLabelText('Che cosa cerca'), { target: { value: 'pattern' } })
    fireEvent.change(rule.getByLabelText("Un'espressione regolare"), { target: { value: '(' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Salva' }))
    expect(await rule.findByText(message)).toBeTruthy()
    expect(dialog.getByText('Una regola non è valida: correggi gli errori indicati.')).toBeTruthy()
    // The first rule goes away: the error must not move to another one.
    fireEvent.click(dialog.getByRole('button', { name: 'Togli la regola 1' }))
    expect(dialog.queryByText(message)).toBeNull()
  })

  it('says in the requests what matched and what was not read', async () => {
    tokenStore.set('test', false)
    const row = {
      request_id: 'req_01',
      recorded_at: '2026-12-31T10:00:00Z',
      model: 'local-chat',
      dialect: 'messages',
      status: 'error',
      http_status: 400,
      attempts: [],
      guardrails: { matches: [{ level: 'project', rule: 'aurora', action: 'block', on: 'request', matches: 2 }], unread: ['image'] },
    }
    mockAdminApi({
      'GET /setup': () => ({ body: { required: false } }),
      'GET /me': () => ({ body: ME }),
      'GET /usage/receipts': () => ({ body: { data: [row], next_cursor: null, local_jaeger: false } }),
    })
    await renderApp('/observability')
    expect(await screen.findByText('Blocca: progetto/aurora · richiesta · 2', {}, { timeout: 3000 })).toBeTruthy()
    expect(screen.getByText('Non letti: immagini')).toBeTruthy()
  })
})
