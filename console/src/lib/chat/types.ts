/**
 * The console chat (ADR-0036): conversations as the browser keeps them. The node never
 * sees these shapes; `request.ts` turns them into Messages requests.
 */

export type AttachmentKind = 'image' | 'pdf' | 'text'

/** A file sent with a user message. Images and PDFs in base64, text files as text. */
export interface Attachment {
  kind: AttachmentKind
  name: string
  mediaType: string
  /** Size of the original file, in bytes. */
  size: number
  data: string
}

/** What an assistant turn keeps of the stream: the blocks a later turn may send back. */
export type AssistantBlock =
  | { type: 'thinking'; thinking: string; signature: string }
  | { type: 'redacted_thinking'; data: string }
  | { type: 'text'; text: string }

export interface UserMessage {
  role: 'user'
  id: string
  text: string
  attachments: Attachment[]
  createdAt: string
}

export interface AssistantMessage {
  role: 'assistant'
  id: string
  /** The logical model that wrote it: signed reasoning goes back only to the same one. */
  model: string
  blocks: AssistantBlock[]
  /** Whether the request asked for reasoning, to tell "none returned" from "none asked". */
  reasoningRequested: boolean
  /** `end_turn`, `max_tokens`, `refusal`...; `aborted` when the user stopped it. */
  stopReason?: string
  usage?: { inputTokens?: number; outputTokens?: number }
  error?: ChatFailure
  createdAt: string
}

export type ChatMessage = UserMessage | AssistantMessage

/** Why a turn failed, in terms the page can translate. */
export interface ChatFailure {
  kind: 'network' | 'unauthorized' | 'forbidden' | 'rejected' | 'too_large' | 'rate_limited' | 'provider' | 'stream' | 'token'
  status?: number
  /** The node's or provider's own message, in English. */
  detail?: string
  retryAfter?: number
}

/** The list entry of a conversation: no messages, so listing stays cheap. */
export interface ConversationSummary {
  id: string
  /** `${userId}:${organizationId}`: conversations are per user and organization. */
  owner: string
  title: string
  createdAt: string
  updatedAt: string
}

export interface Conversation extends ConversationSummary {
  messages: ChatMessage[]
}

export const EFFORTS = ['low', 'medium', 'high', 'max'] as const
export type Effort = (typeof EFFORTS)[number]

export interface ReasoningSettings {
  enabled: boolean
  effort: Effort
}

/** A logical model as the chat needs it, from the node's `/v1/models`. */
export interface ChatModel {
  id: string
  vision: boolean
  documents: boolean
  reasoning: boolean
  contextWindow?: number
  maxOutputTokens?: number
}
