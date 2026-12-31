/**
 * The usage guides of the documentation page (ADR-0033), in reading order. Each has a
 * Markdown file per language under src/docs/<language>/<slug>.md; a test checks that
 * every file exists. Kept apart from the page so the Endpoint page can link to a guide
 * without loading the Markdown.
 */
export const DOC_SLUGS = ['index', 'claude-code', 'codex', 'openai-compatible', 'anthropic-sdk', 'keys-and-limits', 'mcp-servers', 'constraints', 'signed-receipts'] as const

export type DocSlug = (typeof DOC_SLUGS)[number]

export function isDocSlug(value: string | undefined): value is DocSlug {
  return (DOC_SLUGS as readonly string[]).includes(value ?? '')
}

/** Route of a guide; the introduction is the bare /docs. */
export function docPath(slug: DocSlug): string {
  return slug === 'index' ? '/docs' : `/docs/${slug}`
}
