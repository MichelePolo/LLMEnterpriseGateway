import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { describe, expect, it } from 'vitest'

/**
 * Accessibility guard for the semantic palette: every role and the foreground meant to
 * sit on it must reach WCAG AA contrast (4.5:1 for normal text) in both themes.
 */
const css = readFileSync(resolve(import.meta.dirname, '../index.css'), 'utf8')

function block(selector: string): Record<string, string> {
  const start = css.indexOf(`${selector} {`)
  const body = css.slice(start, css.indexOf('\n}', start))
  return Object.fromEntries([...body.matchAll(/--([\w-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]))
}

const light = block(':root')
const dark = { ...light, ...block('.dark') }

function resolveVar(vars: Record<string, string>, name: string): string {
  let value = vars[name]
  for (let i = 0; value?.startsWith('var(') && i < 5; i++) value = vars[value.slice(6, -1)]
  if (!value) throw new Error(`missing --${name}`)
  return value
}

/** oklch(L C H) → relative luminance (via OKLab → linear sRGB, clamped to gamut). */
function luminance(oklch: string): number {
  const m = oklch.match(/oklch\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)/)
  if (!m) throw new Error(`not an opaque oklch color: ${oklch}`)
  const [L, C, H] = [Number(m[1]), Number(m[2]), (Number(m[3]) * Math.PI) / 180]
  const a = C * Math.cos(H)
  const b = C * Math.sin(H)
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3
  const mm = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3
  const clamp = (x: number) => Math.min(1, Math.max(0, x))
  const r = clamp(4.0767416621 * l - 3.3077115913 * mm + 0.2309699292 * s)
  const g = clamp(-1.2684380046 * l + 2.6097574011 * mm - 0.3413193965 * s)
  const bl = clamp(-0.0041960863 * l - 0.7034186147 * mm + 1.707614701 * s)
  return 0.2126 * r + 0.7152 * g + 0.0722 * bl
}

function contrast(vars: Record<string, string>, bg: string, fg: string): number {
  const [x, y] = [luminance(resolveVar(vars, bg)), luminance(resolveVar(vars, fg))]
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05)
}

const PAIRS: [string, string][] = [
  ['background', 'foreground'],
  ['card', 'card-foreground'],
  ['popover', 'popover-foreground'],
  ['primary', 'primary-foreground'],
  ['secondary', 'secondary-foreground'],
  ['muted', 'muted-foreground'],
  ['background', 'muted-foreground'],
  ['accent', 'accent-foreground'],
  ...(['success', 'warning', 'info', 'destructive'] as const).flatMap((t): [string, string][] => [
    [t, `${t}-foreground`],
    [`${t}-subtle`, `${t}-subtle-foreground`],
  ]),
  ['sidebar', 'sidebar-foreground'],
  ['sidebar-accent', 'sidebar-accent-foreground'],
]

describe.each([
  ['light', light],
  ['dark', dark],
])('%s theme', (_name, vars) => {
  it.each(PAIRS)('%s / %s reaches 4.5:1', (bg, fg) => {
    expect(contrast(vars, bg, fg)).toBeGreaterThanOrEqual(4.5)
  })
})
