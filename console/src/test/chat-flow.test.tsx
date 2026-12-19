import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { tokenStore } from '@/auth/token-store'

import { ME, mockAdminApi, problem, renderApp } from './helpers'

const ACCESS = 'lgw_adm_secretsecretsecret1234'
const CHAT_TOKEN = 'eyJhbGciOiJFZERTQSJ9.e30.c2ln'
const ORG = 'org_0000000001'

const MODELS = {
  object: 'list',
  has_more: false,
  data: [
    {
      id: 'claude-fast',
      object: 'model',
      type: 'model',
      created: 0,
      owned_by: ORG,
      display_name: 'claude-fast',
      created_at: '2026-12-18T00:00:00Z',
      gateway: { chat: true, embeddings: false, vision: true, documents: true, reasoning: true, tools: true, max_output_tokens: 64000 },
    },
    {
      id: 'local-chat',
      object: 'model',
      type: 'model',
      created: 0,
      owned_by: ORG,
      display_name: 'local-chat',
      created_at: '2026-12-18T00:00:00Z',
      gateway: { chat: true, embeddings: false, vision: false, documents: false, reasoning: false, tools: true },
    },
    {
      id: 'nomic-embed-text',
      object: 'model',
      type: 'model',
      created: 0,
      owned_by: ORG,
      display_name: 'nomic-embed-text',
      created_at: '2026-12-18T00:00:00Z',
      gateway: { chat: false, embeddings: true, vision: false, documents: false, reasoning: false, tools: false },
    },
  ],
}

/** Typed as records, so handlers answering either way type-check. */
const STREAM: Record<string, string> = { 'Content-Type': 'text/event-stream' }
const RETRY: Record<string, string> = { 'retry-after': '7' }

const sse = (events: [string, unknown][]) => events.map(([name, data]) => `event: ${name}\ndata: ${JSON.stringify(data)}\n\n`).join('')

const ANSWER = sse([
  ['message_start', { type: 'message_start', message: { id: 'msg_1', usage: { input_tokens: 9, output_tokens: 1 } } }],
  ['content_block_start', { type: 'content_block_start', index: 0, content_block: { type: 'thinking', thinking: '', signature: '' } }],
  ['content_block_delta', { type: 'content_block_delta', index: 0, delta: { type: 'thinking_delta', thinking: 'Saluto in italiano.' } }],
  ['content_block_delta', { type: 'content_block_delta', index: 0, delta: { type: 'signature_delta', signature: 'c2ln' } }],
  ['content_block_stop', { type: 'content_block_stop', index: 0 }],
  ['content_block_start', { type: 'content_block_start', index: 1, content_block: { type: 'text', text: '' } }],
  ['content_block_delta', { type: 'content_block_delta', index: 1, delta: { type: 'text_delta', text: '**Ciao**, ecco il codice:\n\n' } }],
  ['content_block_delta', { type: 'content_block_delta', index: 1, delta: { type: 'text_delta', text: '```sh\necho ciao\n```\n\n![x](https://evil.example/p?d=1)' } }],
  ['content_block_stop', { type: 'content_block_stop', index: 1 }],
  ['message_delta', { type: 'message_delta', delta: { stop_reason: 'end_turn' }, usage: { output_tokens: 21 } }],
  ['message_stop', { type: 'message_stop' }],
])

function routes(overrides: Record<string, Parameters<typeof mockAdminApi>[0][string]> = {}, me: unknown = ME) {
  return {
    'GET /setup': () => ({ body: { required: false } }),
    'GET /me': () => ({ body: me }),
    'GET /installation/client-access': () => ({ body: { gateway_url: 'https://llm.example.com/' } }),
    [`GET /organizations/${ORG}/projects`]: () => ({
      body: { data: [{ id: 'prj_0000000001', organization_id: ORG, name: 'default', is_default: true, status: 'active' }], next_cursor: null },
    }),
    [`POST /organizations/${ORG}/chat-tokens`]: () => ({
      status: 201,
      headers: { 'Cache-Control': 'no-store' },
      body: { token: CHAT_TOKEN, token_type: 'Bearer', expires_at: '2099-01-01T00:00:00Z', organization_id: ORG, project_id: 'prj_0000000001' },
    }),
    'GET /v1/models': (req: Request) =>
      req.headers.get('Authorization') === `Bearer ${CHAT_TOKEN}` ? { body: MODELS } : { status: 401, body: { type: 'error', error: { type: 'authentication_error', message: 'bad key' } } },
    'POST /v1/messages': () => ({ raw: ANSWER, headers: STREAM }),
    ...overrides,
  }
}

function attach(file: File) {
  const input = document.querySelector('input[type="file"]') as HTMLInputElement
  Object.defineProperty(input, 'files', { value: [file], configurable: true })
  fireEvent.change(input)
}

/** Opens one of the composer's menus and picks an option. */
async function pick(button: string, option: string | RegExp) {
  fireEvent.pointerDown(await screen.findByRole('button', { name: button }), { button: 0, ctrlKey: false })
  fireEvent.click(await screen.findByRole('menuitemradio', { name: option }))
}

async function type(text: string) {
  const box = await screen.findByLabelText('Scrivi un messaggio…')
  fireEvent.change(box, { target: { value: text } })
  fireEvent.keyDown(box, { key: 'Enter' })
}

beforeEach(() => {
  tokenStore.clear()
  sessionStorage.clear()
  localStorage.clear()
  tokenStore.set(ACCESS, false)
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe('the console chat', () => {
  it('streams an answer from the node with the chat token, reasoning first, rendered safely', async () => {
    const { calls } = mockAdminApi(routes())
    await renderApp('/chat')
    // Model and reasoning are chosen inside the message box.
    const modelButton = await screen.findByRole('button', { name: 'Modello: claude-fast' })
    expect(screen.getByRole('link', { name: 'Chat' }).getAttribute('href')).toBe('/chat')
    expect(modelButton.getAttribute('title')).toBe('Accetta: immagini, PDF, ragionamento')
    expect(screen.getByRole('button', { name: 'Ragionamento: Medio' })).toBeTruthy()
    // Models that cannot chat stay out of the list, and each says what it accepts.
    fireEvent.pointerDown(modelButton, { button: 0, ctrlKey: false })
    const options = await screen.findAllByRole('menuitemradio')
    expect(options.map((o) => o.textContent)).toEqual(['claude-fastimmagini, PDF, ragionamento', 'local-chatsolo testo'])
    fireEvent.click(options[0])

    await type('Ciao!')
    expect(await screen.findByText('Ciao')).toBeTruthy()
    expect(screen.getByText('Ciao').tagName).toBe('STRONG')
    // The reasoning sits, closed, in its own block above the answer.
    expect(document.querySelector('details summary')?.textContent).toBe('Ragionamento')
    expect(screen.getByText('Saluto in italiano.')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Copia il codice' })).toBeTruthy()
    // The model's image is a link, never fetched.
    expect(document.querySelector('img')).toBeNull()
    expect(screen.getByRole('link', { name: '🖼 x' }).getAttribute('rel')).toBe('noreferrer noopener')
    expect(screen.getByText('9 token in ingresso, 21 in uscita')).toBeTruthy()

    const post = calls.find((c) => c.method === 'POST' && c.path === '/v1/messages')
    expect(post?.auth).toBe(`Bearer ${CHAT_TOKEN}`)
    // The node gets no CSRF header (it is not the Admin API) and the Admin API never gets the chat token.
    expect(post?.csrf).toBeNull()
    expect(calls.filter((c) => !c.path.startsWith('/v1/')).every((c) => c.auth !== `Bearer ${CHAT_TOKEN}`)).toBe(true)
    // It lives in memory only: no storage of the browser holds it, and no cookie.
    const stored = [sessionStorage, localStorage].flatMap((s) => Object.keys(s).map((k) => s.getItem(k) ?? ''))
    expect(stored.length).toBeGreaterThan(0)
    expect([...stored, document.cookie].some((v) => v.includes(CHAT_TOKEN))).toBe(false)
    expect(post?.body).toEqual({
      model: 'claude-fast',
      max_tokens: 32000,
      stream: true,
      messages: [{ role: 'user', content: [{ type: 'text', text: 'Ciao!' }] }],
      thinking: { type: 'adaptive', display: 'summarized' },
      output_config: { effort: 'medium' },
    })
    // The token is asked for the default project.
    expect(calls.find((c) => c.path.endsWith('/chat-tokens'))?.body).toEqual({ project_id: 'prj_0000000001' })

    // The conversation is in the list; jsdom has no IndexedDB, and the page says so.
    expect(within(screen.getByRole('navigation', { name: 'Conversazioni' })).getByText('Ciao!')).toBeTruthy()
    expect(screen.getByText('Questo browser non salva le conversazioni: si perdono quando chiudi la scheda.')).toBeTruthy()

    // The next turn sends the signed reasoning back to the same model.
    await type('E adesso?')
    await waitFor(() => expect(calls.filter((c) => c.path === '/v1/messages')).toHaveLength(2))
    const second = calls.filter((c) => c.path === '/v1/messages')[1].body as { messages: { role: string; content: unknown[] }[] }
    expect(second.messages[1]).toEqual({
      role: 'assistant',
      content: [
        { type: 'thinking', thinking: 'Saluto in italiano.', signature: 'c2ln' },
        { type: 'text', text: '**Ciao**, ecco il codice:\n\n```sh\necho ciao\n```\n\n![x](https://evil.example/p?d=1)' },
      ],
    })
  })

  it('takes an image only for a model that reads images', async () => {
    mockAdminApi(routes())
    await renderApp('/chat')
    await pick('Modello: claude-fast', /^local-chat/)
    expect((await screen.findByRole('button', { name: 'Modello: local-chat' })).getAttribute('title')).toBe('Accetta: solo testo')
    // The reasoning menu appears only for models that reason.
    expect(screen.queryByRole('button', { name: /^Ragionamento/ })).toBeNull()
    attach(new File([new Uint8Array([1, 2, 3])], 'foto.png', { type: 'image/png' }))
    expect(await screen.findByText('foto.png: il modello scelto non legge le immagini.')).toBeTruthy()
    await pick('Modello: local-chat', /^claude-fast/)
    attach(new File([new Uint8Array([1, 2, 3])], 'foto.png', { type: 'image/png' }))
    expect(await screen.findByRole('button', { name: 'Togli foto.png' })).toBeTruthy()
    // Back to a model without vision: the draft image goes, and the page says why.
    await pick('Modello: claude-fast', /^local-chat/)
    expect(await screen.findByText('foto.png: tolto, il modello scelto non lo accetta.')).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Togli foto.png' })).toBeNull()
  })

  it('shows a refusal of the node with its reason, and retries', async () => {
    let refuse = true
    const { calls } = mockAdminApi(
      routes({
        'POST /v1/messages': () =>
          refuse
            ? { status: 429, headers: RETRY, body: { type: 'error', error: { type: 'rate_limit_error', message: 'budget exceeded' } } }
            : { raw: ANSWER, headers: STREAM },
      }),
    )
    await renderApp('/chat')
    // With reasoning off the request asks for none.
    await pick('Ragionamento: Medio', 'Spento')
    expect(await screen.findByRole('button', { name: 'Ragionamento: Spento' })).toBeTruthy()
    await type('Ciao!')
    expect(await screen.findByText('Limite di richieste o budget del progetto raggiunto. Riprova fra 7 secondi.')).toBeTruthy()
    expect(screen.getByText('budget exceeded')).toBeTruthy()
    refuse = false
    fireEvent.click(screen.getByRole('button', { name: 'Riprova' }))
    expect(await screen.findByText('Ciao')).toBeTruthy()
    expect(screen.queryByText('budget exceeded')).toBeNull()
    const posts = calls.filter((c) => c.path === '/v1/messages')
    expect(posts.map((c) => 'thinking' in (c.body as object))).toEqual([false, false])
  })

  it('says when the organization has turned the chat off', async () => {
    mockAdminApi(routes({ [`POST /organizations/${ORG}/chat-tokens`]: () => problem(403, 'chat_disabled') }))
    await renderApp('/chat')
    expect(await screen.findByText('Chat spenta')).toBeTruthy()
    expect(screen.getByRole('link', { name: "Puoi riaccenderla dalle impostazioni dell'organizzazione." }).getAttribute('href')).toBe('/organizations')
  })

  it('is not offered to an auditor, who only reads', async () => {
    const auditor = {
      ...ME,
      installation_admin: false,
      organizations: [{ ...ME.organizations[0], roles: ['auditor'], projects: [{ project_id: 'prj_0000000001', name: 'default', role: 'project_viewer' }] }],
    }
    const { calls } = mockAdminApi(routes({}, auditor))
    await renderApp('/chat')
    expect(await screen.findByText('Chat non disponibile')).toBeTruthy()
    expect(screen.queryByRole('link', { name: 'Chat' })).toBeNull()
    expect(calls.some((c) => c.path.endsWith('/chat-tokens'))).toBe(false)
  })

  it('lets the organization turn the chat off from its settings', async () => {
    let settings: Record<string, unknown> = { members_can_create_keys: true }
    const organization = () => ({
      id: ORG,
      name: 'default',
      slug: 'default',
      status: 'active',
      settings,
      created_at: '2026-12-13T08:00:00Z',
      updated_at: '2026-12-13T08:00:00Z',
    })
    const { calls } = mockAdminApi(
      routes({
        'GET /organizations': () => ({ body: { data: [organization()], next_cursor: null } }),
        [`GET /organizations/${ORG}`]: () => ({ body: organization(), headers: { ETag: '"1"' } }),
        [`PATCH /organizations/${ORG}`]: (_req, body) => {
          settings = { ...settings, ...(body as { settings: object }).settings }
          return { body: organization(), headers: { ETag: '"2"', 'X-Config-Version': '3' } }
        },
      }),
    )
    await renderApp('/organizations')
    const row = (await screen.findByText('Chat della console')).nextElementSibling as HTMLElement
    expect(row.textContent).toBe('Sì')
    fireEvent.click(screen.getAllByRole('button', { name: 'Modifica' })[0])
    fireEvent.click(await screen.findByRole('switch', { name: 'Chat della console' }))
    fireEvent.click(screen.getByRole('button', { name: 'Salva' }))
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toMatchObject({ settings: { chat_enabled: false } }))
  })
})
