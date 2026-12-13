/** Content type of JSON Merge Patch (RFC 7396), used by every PATCH of the Admin API. */
export const MERGE_PATCH = { 'Content-Type': 'application/merge-patch+json' } as const

/** Fields of `next` that differ from `prev` (shallow, JSON comparison). */
export function changedFields<T extends Record<string, unknown>>(prev: Partial<T>, next: T): Partial<T> {
  const out: Partial<T> = {}
  for (const k of Object.keys(next) as (keyof T)[]) {
    if (JSON.stringify(prev[k]) !== JSON.stringify(next[k])) out[k] = next[k]
  }
  return out
}

/** "Name: value" lines to a header map, and back. */
export function parseHeaderLines(text: string): Record<string, string> {
  const out: Record<string, string> = {}
  for (const line of text.split('\n')) {
    const i = line.indexOf(':')
    if (i <= 0) continue
    const name = line.slice(0, i).trim()
    if (name) out[name] = line.slice(i + 1).trim()
  }
  return out
}

export function formatHeaderLines(headers: Record<string, string> | undefined): string {
  return Object.entries(headers ?? {})
    .map(([k, v]) => `${k}: ${v}`)
    .join('\n')
}
