import { useQuery } from '@tanstack/react-query'
import { Brain, FolderKanban, History, MessagesSquare, TriangleAlert } from 'lucide-react'
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type DragEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'

import { adminApi, ApiError, call } from '@/api/client'
import { blockedAsMixedContent, GatewayError, listChatModels, streamMessage } from '@/api/gateway'
import { useClientAccess, useProjects } from '@/api/queries'
import { useOrganization, type ProjectRoleName } from '@/auth/organization'
import { useMe } from '@/auth/session'
import { EmptyState } from '@/components/app/empty-state'
import { PAGE_FRAME } from '@/components/app/layout'
import { MissingGatewayUrl } from '@/components/app/missing-gateway-url'
import { ProblemAlert } from '@/components/app/problem-alert'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Skeleton } from '@/components/ui/skeleton'
import { formatBytes, isRefusal, readAttachment, unsupportedBy, type Refusal } from '@/lib/chat/attachments'
import { bodyBytes, buildRequest, MAX_REQUEST_BYTES } from '@/lib/chat/request'
import { readSse } from '@/lib/chat/sse'
import { openBrowserStore, titleFrom, type ConversationStore } from '@/lib/chat/store'
import { applyStreamEvent, emptyStream, keptBlocks, type StreamState } from '@/lib/chat/stream'
import { ChatTokenSource } from '@/lib/chat/token'
import {
  EFFORTS,
  type AssistantMessage,
  type Attachment,
  type ChatFailure,
  type ChatModel,
  type Conversation,
  type ConversationSummary,
  type Effort,
  type ReasoningSettings,
  type UserMessage,
} from '@/lib/chat/types'
import { useProblemMessage } from '@/lib/problems'

import { Composer } from './composer'
import { ConversationList } from './conversation-list'
import { AssistantMessageView, UserMessageView } from './messages'
import { Picker } from './picker'

const MODEL_KEY = (org: string) => `lgw-chat-model:${org}`
const PROJECT_KEY = (org: string) => `lgw-chat-project:${org}`
const REASONING_KEY = 'lgw-chat-reasoning'

function readReasoning(): ReasoningSettings {
  try {
    const v = JSON.parse(localStorage.getItem(REASONING_KEY) ?? '') as Partial<ReasoningSettings>
    return { enabled: v.enabled !== false, effort: EFFORTS.includes(v.effort as Effort) ? (v.effort as Effort) : 'medium' }
  } catch {
    return { enabled: true, effort: 'medium' }
  }
}

/** One redraw per frame at most while a stream arrives (ADR-0036). */
const requestFrame = (cb: () => void): (() => void) => {
  if (globalThis.requestAnimationFrame) {
    const id = globalThis.requestAnimationFrame(cb)
    return () => globalThis.cancelAnimationFrame(id)
  }
  const id = setTimeout(cb, 16)
  return () => clearTimeout(id)
}

function toMessage(base: AssistantMessage, state: StreamState, stopReason?: string, failure?: ChatFailure): AssistantMessage {
  const usage = state.inputTokens !== undefined || state.outputTokens !== undefined ? { inputTokens: state.inputTokens, outputTokens: state.outputTokens } : undefined
  return { ...base, blocks: keptBlocks(state), stopReason: stopReason ?? state.stopReason, usage, error: failure ?? state.error }
}

/**
 * The console chat (ADR-0036): the browser talks to the node at `gateway_url` with the
 * Messages API, authenticated by a short chat token from the Admin API. Conversations
 * stay in the browser.
 */
export function ChatPage() {
  const { t } = useTranslation()
  const org = useOrganization()
  const access = useClientAccess()
  if (!org.current) return null
  if (org.chatProjects.length === 0) {
    return (
      <div className={PAGE_FRAME}>
        <h1 className="sr-only">{t('chat.title')}</h1>
        <EmptyState icon={MessagesSquare} title={t('chat.noAccess.title')} description={t('chat.noAccess.description')} />
      </div>
    )
  }
  // The chat fills the area beside the navigation; its other states keep the usual frame.
  if (access.isPending) return <Skeleton className={`${PAGE_FRAME} h-40`} />
  if (access.isError) return <div className={PAGE_FRAME}><ProblemAlert error={access.error} /></div>
  const url = access.data.gateway_url
  if (!url) return <div className={PAGE_FRAME}><MissingGatewayUrl detail={t('chat.missing')} /></div>
  if (blockedAsMixedContent(url)) {
    return (
      <div className={PAGE_FRAME}>
        <Alert variant="warning">
          <TriangleAlert aria-hidden />
          <AlertTitle>{t('chat.mixedContent.title')}</AlertTitle>
          <AlertDescription>{t('chat.mixedContent.description', { url })}</AlertDescription>
        </Alert>
      </div>
    )
  }
  const orgId = org.current.organization_id
  return <Chat key={orgId} orgId={orgId} gatewayUrl={url} projects={org.chatProjects} isOrgAdmin={org.isOrgAdmin} />
}

function Chat({
  orgId,
  gatewayUrl,
  projects,
  isOrgAdmin,
}: {
  orgId: string
  gatewayUrl: string
  projects: { project_id: string; name: string; role: ProjectRoleName }[]
  isOrgAdmin: boolean
}) {
  const { t } = useTranslation()
  const me = useMe()
  const problemMessage = useProblemMessage()
  const owner = `${me.id}:${orgId}`

  // The project whose rules the chat follows: the remembered one, else the default one.
  const orgProjects = useProjects(orgId)
  const [projectChoice, setProjectChoice] = useState(() => localStorage.getItem(PROJECT_KEY(orgId)))
  const ids = projects.map((p) => p.project_id)
  const remembered = projectChoice && ids.includes(projectChoice) ? projectChoice : null
  const waitingDefault = !remembered && ids.length > 1 && orgProjects.isPending
  const projectId = remembered ?? orgProjects.data?.find((p) => p.is_default && ids.includes(p.id))?.id ?? ids[0]

  const source = useMemo(
    () =>
      new ChatTokenSource(
        async () =>
          (
            await call(
              adminApi.POST('/organizations/{org_id}/chat-tokens', {
                params: { path: { org_id: orgId } },
                body: { project_id: projectId },
              }),
            )
          ).data,
      ),
    [orgId, projectId],
  )

  const models = useQuery({
    queryKey: ['org', orgId, 'chat', projectId, 'models'],
    enabled: !waitingDefault,
    retry: false,
    staleTime: 5 * 60_000,
    queryFn: async ({ signal }) => {
      try {
        return await listChatModels(gatewayUrl, await source.get(), signal)
      } catch (e) {
        // The node may have refused a token signed just before a key change: one more try.
        if (e instanceof GatewayError && e.failure.kind === 'unauthorized') return listChatModels(gatewayUrl, await source.get(true), signal)
        throw e
      }
    },
  })
  const list = useMemo(() => models.data ?? [], [models.data])

  const [modelChoice, setModelChoice] = useState(() => localStorage.getItem(MODEL_KEY(orgId)))
  const model: ChatModel | undefined = list.find((m) => m.id === modelChoice) ?? list[0]
  const [reasoning, setReasoning] = useState(readReasoning)

  // Conversations, in the browser.
  const [store, setStore] = useState<ConversationStore | null>(null)
  const [summaries, setSummaries] = useState<ConversationSummary[]>([])
  const [conversation, setConversation] = useState<Conversation | null>(null)
  useEffect(() => {
    let live = true
    void openBrowserStore().then(async (s) => {
      const items = await s.list(owner)
      if (!live) return
      setStore(s)
      setSummaries(items)
    })
    return () => {
      live = false
    }
  }, [owner])
  const refresh = useCallback(async () => {
    if (store) setSummaries(await store.list(owner))
  }, [store, owner])

  // The draft: attachments of the next message and why some stayed out.
  const [attachments, setAttachments] = useState<Attachment[]>([])
  const [notices, setNotices] = useState<string[]>([])
  const refusalText = (name: string, r: Refusal) =>
    r.reason === 'too_large' ? t('chat.refusal.too_large', { name, limit: formatBytes(r.limit) }) : t(`chat.refusal.${r.reason}`, { name })

  const addFiles = async (files: File[]) => {
    if (files.length === 0) return
    const results = await Promise.all(files.map((f) => readAttachment(f, model)))
    const accepted: Attachment[] = []
    const refused: string[] = []
    results.forEach((r, i) => (isRefusal(r) ? refused.push(refusalText(files[i].name, r)) : accepted.push(r)))
    setAttachments((a) => [...a, ...accepted])
    setNotices(refused)
  }

  const chooseModel = (id: string) => {
    setModelChoice(id)
    localStorage.setItem(MODEL_KEY(orgId), id)
    const next = list.find((m) => m.id === id)
    const dropped = unsupportedBy(attachments, next)
    if (dropped.length > 0) {
      setAttachments((a) => a.filter((x) => !dropped.includes(x)))
      setNotices(dropped.map((a) => t('chat.dropped', { name: a.name })))
    }
  }
  const updateReasoning = (r: ReasoningSettings) => {
    setReasoning(r)
    localStorage.setItem(REASONING_KEY, JSON.stringify(r))
  }

  // The turn being streamed, redrawn at most once per frame.
  const [draft, setDraft] = useState<AssistantMessage | null>(null)
  const [streaming, setStreaming] = useState(false)
  const controller = useRef<AbortController | null>(null)
  const cancelFrame = useRef<(() => void) | null>(null)
  useEffect(
    () => () => {
      controller.current?.abort()
      cancelFrame.current?.()
    },
    [],
  )

  const finish = async (conv: Conversation, message: AssistantMessage) => {
    const next = { ...conv, messages: [...conv.messages, message], updatedAt: new Date().toISOString() }
    setConversation(next)
    if (store) {
      await store.put(next)
      await refresh()
    }
  }

  const run = async (conv: Conversation, chosen: ChatModel) => {
    const base: AssistantMessage = {
      role: 'assistant',
      id: crypto.randomUUID(),
      model: chosen.id,
      blocks: [],
      reasoningRequested: chosen.reasoning && reasoning.enabled,
      createdAt: new Date().toISOString(),
    }
    setConversation(conv)
    const body = JSON.stringify(buildRequest(conv.messages, chosen, reasoning))
    if (bodyBytes(body) > MAX_REQUEST_BYTES) {
      await finish(conv, { ...base, error: { kind: 'too_large' } })
      return
    }
    if (store) void store.put(conv).then(refresh)
    const abort = new AbortController()
    controller.current = abort
    setStreaming(true)
    setDraft(base)
    let state = emptyStream()
    let failure: ChatFailure | undefined
    let aborted = false
    const paint = () => {
      if (cancelFrame.current) return
      cancelFrame.current = requestFrame(() => {
        cancelFrame.current = null
        setDraft(toMessage(base, state))
      })
    }
    try {
      let response: Response
      try {
        response = await streamMessage(gatewayUrl, await source.get(), body, abort.signal)
      } catch (e) {
        if (!(e instanceof GatewayError && e.failure.kind === 'unauthorized')) throw e
        response = await streamMessage(gatewayUrl, await source.get(true), body, abort.signal)
      }
      for await (const event of readSse(response.body as ReadableStream<Uint8Array>)) {
        state = applyStreamEvent(state, event.event, event.data)
        paint()
        if (state.done) break
      }
      if (!state.done) failure = { kind: 'stream' }
    } catch (e) {
      if ((e as Error | undefined)?.name === 'AbortError') aborted = true
      else if (e instanceof GatewayError) failure = e.failure
      else if (e instanceof ApiError) failure = { kind: 'token', detail: problemMessage(e) }
      else failure = { kind: 'stream' }
    }
    cancelFrame.current?.()
    cancelFrame.current = null
    controller.current = null
    setStreaming(false)
    setDraft(null)
    await finish(conv, toMessage(base, state, aborted ? 'aborted' : undefined, failure))
  }

  const send = (text: string): boolean => {
    if (!model || streaming) return false
    const now = new Date().toISOString()
    const user: UserMessage = { role: 'user', id: crypto.randomUUID(), text, attachments, createdAt: now }
    const conv: Conversation = conversation ?? {
      id: crypto.randomUUID(),
      owner,
      title: titleFrom(text, attachments[0]?.name ?? t('chat.untitled')),
      createdAt: now,
      updatedAt: now,
      messages: [],
    }
    setAttachments([])
    setNotices([])
    void run({ ...conv, messages: [...conv.messages, user], updatedAt: now }, model)
    return true
  }

  const retry = () => {
    if (!conversation || !model || streaming) return
    void run({ ...conversation, messages: conversation.messages.slice(0, -1) }, model)
  }

  const openConversation = async (id: string) => {
    if (streaming || !store || id === conversation?.id) return
    const c = await store.get(id)
    if (!c) return
    setConversation(c)
    setAttachments([])
    setNotices([])
    const last = c.messages.findLast((m) => m.role === 'assistant')
    if (last && list.some((m) => m.id === last.model)) setModelChoice(last.model)
  }
  const newConversation = () => {
    if (streaming) return
    setConversation(null)
    setAttachments([])
    setNotices([])
  }
  const rename = async (id: string, title: string) => {
    if (!store) return
    const c = await store.get(id)
    if (!c) return
    await store.put({ ...c, title })
    if (conversation?.id === id) setConversation((cur) => (cur ? { ...cur, title } : cur))
    await refresh()
  }
  const remove = async (id: string) => {
    if (!store) return
    await store.remove(id)
    if (conversation?.id === id) setConversation(null)
    await refresh()
  }
  const removeAll = async () => {
    if (!store) return
    await store.removeAll(owner)
    setConversation(null)
    await refresh()
  }

  // Follow the answer while it arrives, unless the user scrolled up to read.
  const scroller = useRef<HTMLDivElement>(null)
  const stick = useRef(true)
  useLayoutEffect(() => {
    const el = scroller.current
    if (el && stick.current) el.scrollTop = el.scrollHeight
  }, [conversation, draft])

  const [dragging, setDragging] = useState(false)
  const hasFiles = (e: DragEvent) => [...e.dataTransfer.types].includes('Files')
  const onDragOver = (e: DragEvent) => {
    if (!hasFiles(e) || streaming) return
    e.preventDefault()
    setDragging(true)
  }
  const onDragLeave = (e: DragEvent) => {
    if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragging(false)
  }
  const onDrop = (e: DragEvent) => {
    if (!hasFiles(e)) return
    e.preventDefault()
    setDragging(false)
    if (!streaming) void addFiles(Array.from(e.dataTransfer.files))
  }

  const messages = conversation?.messages ?? []
  const lastId = messages.at(-1)?.id
  const historyNotes = [
    model && !model.vision && messages.some((m) => m.role === 'user' && m.attachments.some((a) => a.kind === 'image')) && t('chat.historyNote.vision'),
    model && !model.documents && messages.some((m) => m.role === 'user' && m.attachments.some((a) => a.kind === 'pdf')) && t('chat.historyNote.documents'),
  ].filter((n): n is string => Boolean(n))
  const accepts = (m: ChatModel) =>
    [m.vision && t('chat.capability.vision'), m.documents && t('chat.capability.documents'), m.reasoning && t('chat.capability.reasoning')]
      .filter((c): c is string => Boolean(c))
      .join(', ') || t('chat.capability.text')
  const disabledChat = models.error instanceof ApiError && models.error.code === 'chat_disabled'

  // At the right of the chat on large screens, in a dialog on smaller ones.
  const [listOpen, setListOpen] = useState(false)
  const conversationList = (
    <ConversationList
      items={summaries}
      activeId={conversation?.id ?? null}
      locked={streaming}
      persistent={store?.persistent ?? true}
      onNew={() => {
        newConversation()
        setListOpen(false)
      }}
      onOpen={(id) => {
        void openConversation(id)
        setListOpen(false)
      }}
      onRename={(id, title) => void rename(id, title)}
      onDelete={(id) => void remove(id)}
      onDeleteAll={() => void removeAll()}
    />
  )

  return (
    <div className="flex h-[calc(100svh-3.5rem)] min-h-0">
      <h1 className="sr-only">{t('chat.title')}</h1>
      <section
        aria-label={conversation?.title ?? t('chat.newConversation')}
        className="relative flex min-w-0 flex-1 flex-col"
        onDragOver={onDragOver}
        onDragLeave={onDragLeave}
        onDrop={onDrop}
      >
        <div className="flex justify-end border-b px-4 py-2 lg:hidden">
          <Button type="button" variant="outline" size="sm" onClick={() => setListOpen(true)}>
            <History aria-hidden />
            {t('chat.conversations')}
          </Button>
          <Dialog open={listOpen} onOpenChange={setListOpen}>
            <DialogContent closeLabel={t('common.close')} className="grid max-h-[85svh] grid-rows-[auto_minmax(0,1fr)]">
              <DialogHeader>
                <DialogTitle>{t('chat.conversations')}</DialogTitle>
                <DialogDescription className="sr-only">{t('chat.description')}</DialogDescription>
              </DialogHeader>
              {conversationList}
            </DialogContent>
          </Dialog>
        </div>

        <div
          ref={scroller}
          className="min-h-0 flex-1 overflow-y-auto"
          onScroll={(e) => {
            const el = e.currentTarget
            stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80
          }}
        >
          <div className="mx-auto grid w-full max-w-4xl gap-6 px-4 py-6">
            {models.isError &&
              (disabledChat ? (
                <Alert variant="warning">
                  <TriangleAlert aria-hidden />
                  <AlertTitle>{t('chat.disabled.title')}</AlertTitle>
                  <AlertDescription>
                    <p>{t('chat.disabled.description')}</p>
                    {isOrgAdmin && (
                      <p>
                        <Link className="font-medium underline underline-offset-4" to="/organizations">
                          {t('chat.disabled.admin')}
                        </Link>
                      </p>
                    )}
                  </AlertDescription>
                </Alert>
              ) : models.error instanceof GatewayError ? (
                <Alert variant="destructive">
                  <TriangleAlert aria-hidden />
                  <AlertTitle>{t('chat.modelsFailed')}</AlertTitle>
                  <AlertDescription>
                    <p>
                      {models.error.failure.kind === 'network'
                        ? t('chat.failure.network', { url: gatewayUrl })
                        : t(`chat.failure.${models.error.failure.kind}`, { seconds: models.error.failure.retryAfter })}
                    </p>
                    {models.error.failure.detail && <p className="font-mono text-xs">{models.error.failure.detail}</p>}
                  </AlertDescription>
                </Alert>
              ) : (
                <ProblemAlert error={models.error} />
              ))}
            {models.isSuccess && list.length === 0 && <EmptyState icon={MessagesSquare} title={t('chat.noModels')} />}
            {messages.length === 0 && !draft && list.length > 0 && (
              <div className="text-muted-foreground grid justify-items-center gap-1 py-16 text-center">
                <MessagesSquare aria-hidden className="size-8" />
                <p className="text-foreground font-medium">{t('chat.start')}</p>
                <p className="text-sm">{t('chat.startHint')}</p>
              </div>
            )}
            {messages.map((m) =>
              m.role === 'user' ? (
                <UserMessageView key={m.id} message={m} />
              ) : (
                <AssistantMessageView
                  key={m.id}
                  message={m}
                  streaming={false}
                  gatewayUrl={gatewayUrl}
                  onRetry={m.id === lastId && m.error && !streaming ? retry : undefined}
                />
              ),
            )}
            {draft && <AssistantMessageView message={draft} streaming gatewayUrl={gatewayUrl} />}
          </div>
        </div>

        <div className="mx-auto grid w-full max-w-4xl gap-2 px-4 pb-4">
          {[...historyNotes, ...notices].map((n, i) => (
            <p key={i} role={i >= historyNotes.length ? 'status' : undefined} className="text-muted-foreground text-xs">
              {n}
            </p>
          ))}
          <Composer
            attachments={attachments}
            onRemoveAttachment={(i) => setAttachments((a) => a.filter((_, j) => j !== i))}
            onFiles={(files) => void addFiles(files)}
            onSend={send}
            onStop={() => controller.current?.abort()}
            streaming={streaming}
            disabled={!model}
            tools={
              <>
                {models.isPending ? (
                  <Skeleton className="h-7 w-32" />
                ) : (
                  model && (
                    <Picker
                      label={t('chat.model')}
                      shrink
                      value={model.id}
                      title={`${t('chat.accepts')}: ${accepts(model)}`}
                      disabled={streaming}
                      options={list.map((m) => ({ value: m.id, label: m.id, hint: accepts(m) }))}
                      onChange={chooseModel}
                    />
                  )
                )}
                {model?.reasoning && (
                  <Picker
                    label={t('chat.reasoning')}
                    icon={Brain}
                    value={reasoning.enabled ? reasoning.effort : 'off'}
                    disabled={streaming}
                    options={[
                      { value: 'off', label: t('chat.reasoningOff') },
                      ...EFFORTS.map((e) => ({ value: e, label: t(`chat.effortLevel.${e}`) })),
                    ]}
                    onChange={(v) => updateReasoning(v === 'off' ? { ...reasoning, enabled: false } : { enabled: true, effort: v as Effort })}
                  />
                )}
                {projects.length > 1 && (
                  <Picker
                    label={t('chat.project')}
                    icon={FolderKanban}
                    shrink
                    value={projectId}
                    disabled={streaming}
                    options={projects.map((p) => ({ value: p.project_id, label: p.name }))}
                    onChange={(id) => {
                      setProjectChoice(id)
                      localStorage.setItem(PROJECT_KEY(orgId), id)
                    }}
                  />
                )}
              </>
            }
          />
        </div>

        {dragging && (
          <div className="bg-background/80 border-primary pointer-events-none absolute inset-2 flex items-center justify-center rounded-xl border-2 border-dashed">
            <p className="text-foreground font-medium">{t('chat.dropHere')}</p>
          </div>
        )}
      </section>
      <aside className="hidden w-64 shrink-0 flex-col border-l p-3 lg:flex">{conversationList}</aside>
    </div>
  )
}
