import type { Schemas } from '@/api/client'

export type ProviderFamily = Schemas['ProviderFamily']

export const FAMILIES: ProviderFamily[] = [
  'anthropic',
  'openai',
  'xai',
  'google',
  'openai_compatible',
  'ollama',
  'vllm',
  'lmstudio',
]

/** Families that need a base_url: servers hosted in house. */
export const SELF_HOSTED: ProviderFamily[] = ['openai_compatible', 'ollama', 'vllm', 'lmstudio']

/**
 * Typical address of each self-hosted server, shown as placeholder. The adapter appends
 * `/v1/chat/completions`, so the URL stops before `/v1`.
 */
export const URL_PLACEHOLDER: Partial<Record<ProviderFamily, string>> = {
  ollama: 'http://127.0.0.1:11434',
  vllm: 'http://vllm.internal:8000',
  lmstudio: 'http://127.0.0.1:1234',
  openai_compatible: 'https://llm.internal',
}

/**
 * Families the gateway node cannot serve yet (docs/spec/bifrost.md, adapter status): the
 * console lets you configure them but warns that requests will be refused.
 */
export const NOT_SERVED_YET: ProviderFamily[] = ['xai', 'google']

/** Typical upstream model name of each family, shown as placeholder in the deployment form. */
export const MODEL_PLACEHOLDER: Record<ProviderFamily, string> = {
  anthropic: 'claude-sonnet-4-6',
  openai: 'gpt-4o-mini',
  xai: 'grok-4',
  google: 'gemini-2.5-flash',
  openai_compatible: 'llama3.1:70b',
  ollama: 'llama3.1:8b',
  vllm: 'meta-llama/Llama-3.1-70B-Instruct',
  lmstudio: 'qwen2.5-7b-instruct',
}

export const HEALTH_TONE = {
  healthy: 'success',
  degraded: 'warning',
  down: 'destructive',
  unknown: 'neutral',
} as const
