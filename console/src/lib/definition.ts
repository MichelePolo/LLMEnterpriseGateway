/**
 * Text written by an MCP server, for an administrator who has to judge it: always shown
 * as text, with what the eye would miss made visible.
 */

/**
 * Controls, invisible and direction-changing characters, private and unassigned ones. The
 * variation selector and the joiner that make up an emoji are not hidden: they are seen.
 */
const HIDDEN =
  /(?!\uFE0F(?<=\p{Emoji}\uFE0F))(?!(?<=\p{Extended_Pictographic}(?:\uFE0F|\p{Emoji_Modifier})?)\u200D\p{Extended_Pictographic})(?:[^\P{C}\n\t]|[\p{Zl}\p{Zp}\u115F\u1160\u3164\uFFA0]|\u034F|\p{Variation_Selector})/gu

export function hasHidden(text: string): boolean {
  return text.search(HIDDEN) >= 0
}

/** The text with every hidden character written as `\u{…}`. */
export function visible(text: string): string {
  return text.replace(HIDDEN, (c) => `\\u{${c.codePointAt(0)!.toString(16).toUpperCase()}}`)
}

/** Members in one order, so that two definitions differ only where they say something else. */
function ordered(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(ordered)
  if (value === null || typeof value !== 'object') return value
  const entries = Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1))
  return Object.fromEntries(entries.map(([k, v]) => [k, ordered(v)]))
}

/**
 * A definition as readable text: indented JSON where the line breaks of the strings are
 * real ones. Quotes inside a string stay escaped, so its text cannot pass for a member.
 */
export function definitionText(value: unknown): string {
  if (typeof value === 'string') return value
  return JSON.stringify(ordered(value), null, 2).replace(/\\(.)/g, (escape, c) => (c === 'n' ? '\n    ' : escape))
}

export type DiffLine = { type: 'same' | 'added' | 'removed'; text: string }
/** Above this many comparisons the differing part is shown whole. */
const MAX_CELLS = 4_000_000

/** Differences between two texts, line by line (longest common subsequence). */
export function lineDiff(before: string, after: string): DiffLine[] {
  const a = before.split('\n')
  const b = after.split('\n')
  let start = 0
  while (start < a.length && start < b.length && a[start] === b[start]) start++
  let end = 0
  while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++
  const [x, y] = [a.slice(start, a.length - end), b.slice(start, b.length - end)]
  const line = (type: DiffLine['type']) => (text: string) => ({ type, text })
  const same = (lines: string[]) => lines.map(line('same'))
  return [...same(a.slice(0, start)), ...middle(x, y), ...same(a.slice(a.length - end))]

  function middle(x: string[], y: string[]): DiffLine[] {
    if (x.length * y.length > MAX_CELLS) return [...x.map(line('removed')), ...y.map(line('added'))]
    const width = y.length + 1
    // length[i * width + j]: longest common subsequence of x from i and y from j.
    const length = new Uint32Array((x.length + 1) * width)
    for (let i = x.length - 1; i >= 0; i--)
      for (let j = y.length - 1; j >= 0; j--)
        length[i * width + j] =
          x[i] === y[j] ? length[(i + 1) * width + j + 1] + 1 : Math.max(length[(i + 1) * width + j], length[i * width + j + 1])
    const out: DiffLine[] = []
    let [i, j] = [0, 0]
    while (i < x.length || j < y.length) {
      if (i < x.length && j < y.length && x[i] === y[j]) {
        out.push({ type: 'same', text: x[i] })
        i++
        j++
      } else if (j === y.length || (i < x.length && length[(i + 1) * width + j] >= length[i * width + j + 1])) {
        out.push({ type: 'removed', text: x[i++] })
      } else {
        out.push({ type: 'added', text: y[j++] })
      }
    }
    return out
  }
}
