import type { AssistantBlock, ChatFailure } from './types'

/**
 * The assistant turn being streamed. `blocks` follows the stream's `index`; blocks the
 * chat does not show (tool calls of a misconfigured client, server tools) stay `null`.
 */
export interface StreamState {
  blocks: (AssistantBlock | null)[]
  stopReason?: string
  inputTokens?: number
  outputTokens?: number
  error?: ChatFailure
  done: boolean
}

export function emptyStream(): StreamState {
  return { blocks: [], done: false }
}

type Json = Record<string, unknown>

const str = (v: unknown): string => (typeof v === 'string' ? v : '')
const num = (v: unknown): number | undefined => (typeof v === 'number' ? v : undefined)
const obj = (v: unknown): Json => (v && typeof v === 'object' ? (v as Json) : {})

function startBlock(block: Json): AssistantBlock | null {
  switch (block.type) {
    case 'thinking':
      return { type: 'thinking', thinking: str(block.thinking), signature: str(block.signature) }
    case 'redacted_thinking':
      return { type: 'redacted_thinking', data: str(block.data) }
    case 'text':
      return { type: 'text', text: str(block.text) }
    default:
      return null
  }
}

function applyDelta(block: AssistantBlock | null, delta: Json): AssistantBlock | null {
  if (!block) return null
  if (block.type === 'text' && delta.type === 'text_delta') return { ...block, text: block.text + str(delta.text) }
  if (block.type === 'thinking' && delta.type === 'thinking_delta') return { ...block, thinking: block.thinking + str(delta.thinking) }
  if (block.type === 'thinking' && delta.type === 'signature_delta') return { ...block, signature: block.signature + str(delta.signature) }
  return block
}

/**
 * Folds one Messages stream event into the turn. Pure: the page keeps the state in a
 * ref and redraws at most once per frame.
 */
export function applyStreamEvent(state: StreamState, name: string, data: string): StreamState {
  let event: Json
  try {
    event = obj(JSON.parse(data))
  } catch {
    return state
  }
  const type = str(event.type) || name
  const index = num(event.index)
  switch (type) {
    case 'message_start': {
      const usage = obj(obj(event.message).usage)
      return { ...state, inputTokens: num(usage.input_tokens) ?? state.inputTokens }
    }
    case 'content_block_start': {
      if (index === undefined) return state
      const blocks = [...state.blocks]
      blocks[index] = startBlock(obj(event.content_block))
      return { ...state, blocks }
    }
    case 'content_block_delta': {
      if (index === undefined) return state
      const blocks = [...state.blocks]
      blocks[index] = applyDelta(blocks[index] ?? null, obj(event.delta))
      return { ...state, blocks }
    }
    case 'message_delta': {
      const delta = obj(event.delta)
      const usage = obj(event.usage)
      return {
        ...state,
        stopReason: str(delta.stop_reason) || state.stopReason,
        outputTokens: num(usage.output_tokens) ?? state.outputTokens,
        inputTokens: num(usage.input_tokens) ?? state.inputTokens,
      }
    }
    case 'message_stop':
      return { ...state, done: true }
    case 'error': {
      const error = obj(event.error)
      return { ...state, done: true, error: { kind: 'stream', detail: str(error.message) || str(error.type) } }
    }
    default:
      return state
  }
}

/** The blocks worth keeping: shown ones, with empty text blocks dropped. */
export function keptBlocks(state: StreamState): AssistantBlock[] {
  return state.blocks.filter((b): b is AssistantBlock => b !== null && !(b.type === 'text' && b.text === ''))
}
