import type { ChatMessage, Conversation, ConversationSummary } from './types'

/**
 * Where conversations live (ADR-0036): in the browser, per user and organization, never
 * on the server. The list reads summaries only; messages, attachments included, load
 * when a conversation opens.
 */
export interface ConversationStore {
  /** False when the browser keeps nothing (no IndexedDB): the page says so. */
  readonly persistent: boolean
  list(owner: string): Promise<ConversationSummary[]>
  get(id: string): Promise<Conversation | undefined>
  put(conversation: Conversation): Promise<void>
  remove(id: string): Promise<void>
  removeAll(owner: string): Promise<void>
}

const newestFirst = (a: ConversationSummary, b: ConversationSummary) => b.updatedAt.localeCompare(a.updatedAt)

function summaryOf({ id, owner, title, createdAt, updatedAt }: Conversation): ConversationSummary {
  return { id, owner, title, createdAt, updatedAt }
}

/** A store that forgets everything with the tab: tests, and browsers without IndexedDB. */
export function memoryStore(): ConversationStore {
  const items = new Map<string, Conversation>()
  return {
    persistent: false,
    list: async (owner) => [...items.values()].filter((c) => c.owner === owner).map(summaryOf).sort(newestFirst),
    get: async (id) => structuredClone(items.get(id)),
    put: async (c) => void items.set(c.id, structuredClone(c)),
    remove: async (id) => void items.delete(id),
    removeAll: async (owner) => {
      for (const [id, c] of items) if (c.owner === owner) items.delete(id)
    },
  }
}

const DB_NAME = 'lgw-chat'
const DB_VERSION = 1
const SUMMARIES = 'conversations'
const MESSAGES = 'messages'

function done<T>(request: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result)
    request.onerror = () => reject(request.error)
  })
}

function committed(tx: IDBTransaction): Promise<void> {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve()
    tx.onerror = () => reject(tx.error)
    tx.onabort = () => reject(tx.error)
  })
}

function open(factory: IDBFactory): Promise<IDBDatabase> {
  const request = factory.open(DB_NAME, DB_VERSION)
  request.onupgradeneeded = () => {
    const db = request.result
    db.createObjectStore(SUMMARIES, { keyPath: 'id' }).createIndex('owner', 'owner')
    db.createObjectStore(MESSAGES, { keyPath: 'id' })
  }
  return done(request)
}

/** Conversations in IndexedDB: summaries and messages in two stores, written together. */
export function indexedDbStore(factory: IDBFactory): ConversationStore {
  let db: Promise<IDBDatabase> | undefined
  const database = () => (db ??= open(factory))
  return {
    persistent: true,
    async list(owner) {
      const tx = (await database()).transaction(SUMMARIES, 'readonly')
      const rows = await done(tx.objectStore(SUMMARIES).index('owner').getAll(owner) as IDBRequest<ConversationSummary[]>)
      return rows.sort(newestFirst)
    },
    async get(id) {
      const tx = (await database()).transaction([SUMMARIES, MESSAGES], 'readonly')
      const [summary, body] = await Promise.all([
        done(tx.objectStore(SUMMARIES).get(id) as IDBRequest<ConversationSummary | undefined>),
        done(tx.objectStore(MESSAGES).get(id) as IDBRequest<{ id: string; messages: ChatMessage[] } | undefined>),
      ])
      return summary ? { ...summary, messages: body?.messages ?? [] } : undefined
    },
    async put(c) {
      const tx = (await database()).transaction([SUMMARIES, MESSAGES], 'readwrite')
      tx.objectStore(SUMMARIES).put(summaryOf(c))
      tx.objectStore(MESSAGES).put({ id: c.id, messages: c.messages })
      await committed(tx)
    },
    async remove(id) {
      const tx = (await database()).transaction([SUMMARIES, MESSAGES], 'readwrite')
      tx.objectStore(SUMMARIES).delete(id)
      tx.objectStore(MESSAGES).delete(id)
      await committed(tx)
    },
    async removeAll(owner) {
      const d = await database()
      const ids = await done(
        d.transaction(SUMMARIES, 'readonly').objectStore(SUMMARIES).index('owner').getAllKeys(owner),
      )
      const tx = d.transaction([SUMMARIES, MESSAGES], 'readwrite')
      for (const id of ids) {
        tx.objectStore(SUMMARIES).delete(id)
        tx.objectStore(MESSAGES).delete(id)
      }
      await committed(tx)
    },
  }
}

/** IndexedDB when the browser has it and lets the page open it, the memory otherwise. */
export async function openBrowserStore(): Promise<ConversationStore> {
  if (!globalThis.indexedDB) return memoryStore()
  const store = indexedDbStore(globalThis.indexedDB)
  try {
    await store.list('')
    return store
  } catch {
    return memoryStore()
  }
}

/** A conversation's title: its first line, short. */
export function titleFrom(text: string, fallback: string): string {
  const line = text.trim().split('\n')[0]?.trim() ?? ''
  if (!line) return fallback
  return line.length > 60 ? `${line.slice(0, 59)}…` : line
}
