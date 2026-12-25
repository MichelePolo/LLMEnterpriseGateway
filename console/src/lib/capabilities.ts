import type { Schemas } from '@/api/client'

/** Boolean capabilities an administrator can override; the rest keep the family default. */
export const BOOLEAN_CAPABILITIES = [
  'chat',
  'tools',
  'streaming_tools',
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

/** The capabilities a capability test measures, in the order of the suite (ADR-0056). */
export const PROBES = ['tools', 'streaming_tools', 'structured_output', 'vision', 'reasoning'] as const

export type Probe = (typeof PROBES)[number]
export type ObservedCapability = Schemas['ObservedCapability']

/**
 * What an observed outcome says of a declared capability:
 * - `confirmed`: declared and passed; `confirmedNo`: not declared and failed;
 * - `contradicted`: declared but failed, the case the console must show;
 * - `extra`: not declared but passed;
 * - `inconclusive`: the test could not tell, never a contradiction;
 * - `stale`: tested on another model or provider, no longer telling;
 * - `untested`: no outcome yet.
 */
export type Verdict = 'confirmed' | 'confirmedNo' | 'contradicted' | 'extra' | 'inconclusive' | 'stale' | 'untested'

export function verdict(declared: boolean | undefined, observed: ObservedCapability | undefined): Verdict {
  if (!observed) return 'untested'
  if (observed.stale) return 'stale'
  if (observed.outcome === 'inconclusive') return 'inconclusive'
  const passed = observed.outcome === 'passed'
  if (declared) return passed ? 'confirmed' : 'contradicted'
  return passed ? 'extra' : 'confirmedNo'
}

/**
 * The outcomes «Applica» would change: passed or failed, not stale, and different from
 * the declared value. Applying one that already matches would only pin the family default.
 */
export function toApply(
  declared: Partial<Record<Probe, boolean | undefined>>,
  observed: Partial<Record<Probe, ObservedCapability>>,
): Probe[] {
  return PROBES.filter((p) => {
    const v = verdict(declared[p], observed[p])
    return v === 'contradicted' || v === 'extra'
  })
}
