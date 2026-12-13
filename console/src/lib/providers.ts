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

export const HEALTH_TONE = {
  healthy: 'success',
  degraded: 'warning',
  down: 'destructive',
  unknown: 'neutral',
} as const
