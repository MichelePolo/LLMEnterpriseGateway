import type { Attachment, AttachmentKind, ChatModel } from './types'

const KiB = 1024
const MiB = KiB * KiB

/** A file size as people read it. */
export function formatBytes(bytes: number): string {
  if (bytes < KiB) return `${bytes} B`
  if (bytes < MiB) return `${Math.round(bytes / KiB)} KB`
  return `${Number((bytes / MiB).toFixed(1))} MB`
}

/** Image types the Messages API accepts. */
export const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'] as const

/**
 * Per-file limits. Images: the strictest provider limit. PDFs: what still fits, in
 * base64, under the node's 32 MiB. Text: a file a conversation can carry at every turn.
 */
export const MAX_BYTES: Record<AttachmentKind, number> = { image: 5 * MiB, pdf: 23 * MiB, text: 1 * MiB }

const TEXT_TYPES = new Set([
  'application/json',
  'application/ld+json',
  'application/xml',
  'application/yaml',
  'application/x-yaml',
  'application/toml',
  'application/javascript',
  'application/typescript',
  'application/x-sh',
  'application/sql',
  'application/x-ndjson',
])

const TEXT_EXTENSIONS = new Set(
  (
    'txt md markdown csv tsv json jsonl ndjson yaml yml toml xml html htm css scss js mjs cjs jsx ts tsx ' +
    'py rb rs go java kt kts scala c h cc cpp hpp cs swift php pl lua r sql sh bash zsh fish ps1 ' +
    'ini cfg conf properties log diff patch tex rst adoc gradle dockerfile makefile vue svelte graphql proto'
  ).split(' '),
)

function extension(name: string): string {
  const base = name.toLowerCase().split('/').pop() ?? ''
  const dot = base.lastIndexOf('.')
  return dot === -1 ? base : base.slice(dot + 1)
}

/** What a file would travel as, or null when the chat does not take it. */
export function kindOf(file: { name: string; type: string }): AttachmentKind | null {
  const type = file.type.toLowerCase()
  if ((IMAGE_TYPES as readonly string[]).includes(type)) return 'image'
  if (type === 'application/pdf' || (!type && extension(file.name) === 'pdf')) return 'pdf'
  if (type.startsWith('text/') || TEXT_TYPES.has(type) || TEXT_EXTENSIONS.has(extension(file.name))) return 'text'
  return null
}

/** Why a file stays out, in terms the page translates. */
export type Refusal =
  | { reason: 'unsupported' }
  | { reason: 'no_vision' }
  | { reason: 'no_documents' }
  | { reason: 'too_large'; limit: number }
  | { reason: 'not_utf8' }
  | { reason: 'unreadable' }

/** Checks a file against the model before reading it, so the user learns why at once. */
export function check(file: { name: string; type: string; size: number }, model: ChatModel | undefined): Refusal | null {
  const kind = kindOf(file)
  if (!kind) return { reason: 'unsupported' }
  if (kind === 'image' && !model?.vision) return { reason: 'no_vision' }
  if (kind === 'pdf' && !model?.documents) return { reason: 'no_documents' }
  if (file.size > MAX_BYTES[kind]) return { reason: 'too_large', limit: MAX_BYTES[kind] }
  return null
}

/** The base64 of a file, through the browser's own encoder. */
function base64Of(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onerror = () => reject(reader.error ?? new Error('read failed'))
    reader.onload = () => {
      const url = String(reader.result)
      resolve(url.slice(url.indexOf(',') + 1))
    }
    reader.readAsDataURL(file)
  })
}

/** Reads an accepted file into an attachment. Text must be valid UTF-8. */
export async function readAttachment(file: File, model: ChatModel | undefined): Promise<Attachment | Refusal> {
  const refusal = check(file, model)
  if (refusal) return refusal
  const kind = kindOf(file) as AttachmentKind
  try {
    if (kind === 'text') {
      let text: string
      try {
        text = new TextDecoder('utf-8', { fatal: true }).decode(await file.arrayBuffer())
      } catch {
        return { reason: 'not_utf8' }
      }
      return { kind, name: file.name, mediaType: file.type || 'text/plain', size: file.size, data: text }
    }
    const mediaType = kind === 'pdf' ? 'application/pdf' : file.type.toLowerCase()
    return { kind, name: file.name, mediaType, size: file.size, data: await base64Of(file) }
  } catch {
    return { reason: 'unreadable' }
  }
}

export function isRefusal(v: Attachment | Refusal): v is Refusal {
  return 'reason' in v
}

/**
 * Attachments of a draft the newly chosen model no longer takes: the page drops them
 * and says so, rather than letting the send fail.
 */
export function unsupportedBy(attachments: Attachment[], model: ChatModel | undefined): Attachment[] {
  return attachments.filter((a) => (a.kind === 'image' && !model?.vision) || (a.kind === 'pdf' && !model?.documents))
}
