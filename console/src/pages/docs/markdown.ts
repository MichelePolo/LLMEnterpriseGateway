import { createMarkdown, type Markdown, type Node, type VChild, type VElement } from 'mdlib-pure'
import { gfm } from 'mdlib-pure/gfm'
import { headings } from 'mdlib-pure/headings'

import type { DocSlug } from '@/lib/docs'

/**
 * The guides, bundled into the lazily loaded documentation page: nothing to fetch when
 * reading, and the guides always match the console they describe.
 */
export const GUIDE_SOURCES = import.meta.glob<string>('/src/docs/*/*.md', { query: '?raw', import: 'default', eager: true })

/** A guide in the reader's language, in Italian (the reference) when missing. */
export function guideSource(language: string, slug: DocSlug): string {
  return GUIDE_SOURCES[`/src/docs/${language}/${slug}.md`] ?? GUIDE_SOURCES[`/src/docs/it/${slug}.md`] ?? ''
}

export const ALERT_KINDS = ['note', 'tip', 'important', 'warning', 'caution'] as const
export type AlertKind = (typeof ALERT_KINDS)[number]

/** Colours of the GitHub alerts (`> [!NOTE]`…), from the semantic palette only. */
const ALERT_CLASSES: Record<AlertKind, string> = {
  note: 'bg-info-subtle text-info-subtle-foreground',
  tip: 'bg-success-subtle text-success-subtle-foreground',
  important: 'bg-info-subtle text-info-subtle-foreground',
  warning: 'bg-warning-subtle text-warning-subtle-foreground',
  caution: 'bg-destructive-subtle text-destructive-subtle-foreground',
}

/**
 * A Markdown renderer for the guides (ADR-0033): GFM, heading ids for the table of
 * contents, external links in a new tab, alert titles in the reader's language.
 * Raw HTML stays off, as by default: the output is React elements, never innerHTML.
 */
export function guideMarkdown(alertTitle: (kind: AlertKind) => string): Markdown {
  return createMarkdown({
    plugins: [
      ...gfm(),
      headings({ prefix: 'doc-' }),
      {
        name: 'lgw-alerts',
        render: {
          alert: (node, r) => {
            const kind = ALERT_KINDS.find((k) => k === node.kind) ?? 'note'
            return r.h(
              'div',
              { class: `my-4 rounded-lg px-4 py-0.5 ${ALERT_CLASSES[kind]}`, role: 'note' },
              r.h('p', { class: 'font-semibold' }, alertTitle(kind)),
              r.children(node),
            )
          },
        },
      },
    ],
    attributes: (node: Node) =>
      node.type === 'link' && /^https?:\/\//i.test(String(node.url)) ? { target: '_blank', rel: 'noreferrer' } : null,
  })
}

/** The text of a VNode, as the copy button of a code block wants it. */
export function textOf(node: VChild): string {
  if (typeof node === 'string') return node
  if (!node || !('tag' in node)) return ''
  return node.children.map(textOf).join('')
}

export function isCodeBlock(node: VChild): node is VElement {
  return typeof node === 'object' && node !== null && 'tag' in node && node.tag === 'pre'
}

/**
 * Puts the gateway URL in the examples. The guides write `{{gateway_url}}` only inside
 * code, so a URL is never read as Markdown.
 */
export function fillGatewayUrl(source: string, url: string): string {
  return source.replaceAll('{{gateway_url}}', url)
}
