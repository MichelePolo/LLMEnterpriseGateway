import type { components } from '@/api/inference'

import type { AssistantMessage, Attachment, ChatMessage, ChatModel, ReasoningSettings } from './types'

export type MessageRequest = components['schemas']['MessageRequest']
type Block = Record<string, unknown>
type Turn = { role: 'user' | 'assistant'; content: Block[] }

/** The node refuses bodies over 32 MiB (`413 request_too_large`, inference-api.md). */
export const MAX_REQUEST_BYTES = 32 * 1024 * 1024

/** Output budget when the model does not declare one, and the chat's ceiling. */
const DEFAULT_MAX_TOKENS = 8192
const CEILING_MAX_TOKENS = 32000

/**
 * An attachment as a content block. An image or PDF earlier in the conversation that
 * the current model cannot read becomes a short note, so a model change does not fail.
 */
function attachmentBlock(a: Attachment, model: ChatModel): Block {
  switch (a.kind) {
    case 'image':
      if (!model.vision) return { type: 'text', text: `[image not sent, the model does not read images: ${a.name}]` }
      return { type: 'image', source: { type: 'base64', media_type: a.mediaType, data: a.data } }
    case 'pdf':
      if (!model.documents) return { type: 'text', text: `[PDF not sent, the model does not read documents: ${a.name}]` }
      return { type: 'document', source: { type: 'base64', media_type: 'application/pdf', data: a.data }, title: a.name }
    case 'text':
      // Text files travel as text, so every model reads them (ADR-0036).
      return { type: 'text', text: `<file name="${a.name.replaceAll('"', "'")}">\n${a.data}\n</file>` }
  }
}

/**
 * What an assistant turn sends back. Signed reasoning goes back intact, but only to the
 * model that wrote it, and only when complete: a stream stopped halfway has no signature.
 */
function assistantContent(m: AssistantMessage, model: string): Block[] {
  const same = m.model === model
  return m.blocks.flatMap((b): Block[] => {
    if (b.type === 'text') return b.text ? [{ type: 'text', text: b.text }] : []
    if (!same) return []
    if (b.type === 'thinking') return b.signature ? [{ type: 'thinking', thinking: b.thinking, signature: b.signature }] : []
    return [{ type: 'redacted_thinking', data: b.data }]
  })
}

/**
 * The turns of a conversation as Messages wants them. A failed turn with nothing to say
 * is left out, and the user messages around it merge into one turn.
 */
export function toTurns(messages: ChatMessage[], model: ChatModel): Turn[] {
  const turns: Turn[] = []
  for (const m of messages) {
    const content =
      m.role === 'user'
        ? [...m.attachments.map((a) => attachmentBlock(a, model)), ...(m.text.trim() ? [{ type: 'text', text: m.text }] : [])]
        : assistantContent(m, model.id)
    if (content.length === 0) continue
    const last = turns.at(-1)
    if (last?.role === m.role) last.content.push(...content)
    else turns.push({ role: m.role, content })
  }
  return turns
}

/**
 * The streaming Messages request for the next assistant turn. Reasoning is asked only of
 * models that accept it, as adaptive thinking with a readable summary and an effort.
 */
export function buildRequest(messages: ChatMessage[], model: ChatModel, reasoning: ReasoningSettings): MessageRequest {
  const request: MessageRequest = {
    model: model.id,
    max_tokens: Math.min(model.maxOutputTokens ?? DEFAULT_MAX_TOKENS, CEILING_MAX_TOKENS),
    stream: true,
    messages: toTurns(messages, model),
  }
  if (model.reasoning && reasoning.enabled) {
    request.thinking = { type: 'adaptive', display: 'summarized' }
    request.output_config = { effort: reasoning.effort }
  }
  return request
}

/** Size in bytes of a serialized body, as it will travel (UTF-8). */
export function bodyBytes(body: string): number {
  return new TextEncoder().encode(body).length
}
