/** Boolean capabilities an administrator can override; the rest keep the family default. */
export const BOOLEAN_CAPABILITIES = [
  'chat',
  'tools',
  'parallel_tool_calls',
  'vision',
  'documents',
  'reasoning',
  'opaque_reasoning',
  'prompt_caching',
  'structured_output',
  'logprobs',
  'supports_n',
  'supports_freeform_tools',
  'embeddings',
] as const
