import type { operations, paths } from '@/api/inference'
import type { DocSlug } from '@/lib/docs'

/**
 * The inference endpoints by use case, for the Endpoint page and the key dialog
 * (ADR-0033). Paths, methods and operation ids are checked against the types generated
 * from spec/openapi/inference.yaml: an endpoint the contract does not have does not compile.
 */
export type InferencePath = keyof paths

type Method = 'get' | 'post'
/** The methods the contract defines on `P`. */
type MethodOf<P extends InferencePath> = { [M in Method]: undefined extends paths[P][M] ? never : M }[Method]

export type Endpoint = {
  [P in InferencePath]: {
    path: P
    method: MethodOf<P>
    /** The contract's operationId; it also names the description under `endpoints.operation.`. */
    operation: keyof operations
  }
}[InferencePath]

export type UseCaseKey = 'anthropic' | 'responses' | 'chat' | 'embeddings' | 'models' | 'mcp'

export interface UseCase {
  key: UseCaseKey
  /**
   * What the client is configured with, after the gateway URL: Claude Code and the
   * Anthropic SDK append `/v1/...` themselves, the OpenAI SDK and Codex want it.
   */
  base: '' | '/v1' | '/mcp/{server}'
  endpoints: Endpoint[]
  /** The guides that explain how to configure the clients of this use case. */
  guides: DocSlug[]
}

export const USE_CASES: UseCase[] = [
  {
    key: 'anthropic',
    base: '',
    endpoints: [
      { method: 'post', path: '/v1/messages', operation: 'createMessage' },
      { method: 'post', path: '/v1/messages/count_tokens', operation: 'countMessageTokens' },
    ],
    guides: ['claude-code', 'anthropic-sdk', 'constraints'],
  },
  {
    key: 'responses',
    base: '/v1',
    endpoints: [{ method: 'post', path: '/v1/responses', operation: 'createResponse' }],
    guides: ['codex', 'constraints'],
  },
  {
    key: 'chat',
    base: '/v1',
    endpoints: [{ method: 'post', path: '/v1/chat/completions', operation: 'createChatCompletion' }],
    guides: ['openai-compatible', 'constraints'],
  },
  {
    key: 'embeddings',
    base: '/v1',
    endpoints: [{ method: 'post', path: '/v1/embeddings', operation: 'createEmbedding' }],
    guides: ['openai-compatible', 'constraints'],
  },
  {
    key: 'models',
    base: '/v1',
    endpoints: [
      { method: 'get', path: '/v1/models', operation: 'listModels' },
      { method: 'get', path: '/v1/models/{model}', operation: 'retrieveModel' },
    ],
    guides: ['keys-and-limits'],
  },
  {
    key: 'mcp',
    base: '/mcp/{server}',
    endpoints: [{ method: 'post', path: '/mcp/{server}', operation: 'callMcpServer' }],
    guides: ['mcp-servers'],
  },
]

/** The base URLs shown when a key is created: one per kind of client. */
export const CLIENT_BASES: { key: 'claudeCode' | 'codex' | 'openai'; base: UseCase['base'] }[] = [
  { key: 'claudeCode', base: '' },
  { key: 'codex', base: '/v1' },
  { key: 'openai', base: '/v1' },
]
