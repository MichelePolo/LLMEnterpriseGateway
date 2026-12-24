import { visit } from 'mdlib-pure'
import { toc } from 'mdlib-pure/headings'
import { describe, expect, it } from 'vitest'

import { NAV_SECTIONS } from '@/components/app/navigation'
import { DOC_SLUGS, isDocSlug } from '@/lib/docs'
import { GUIDE_SOURCES, fillGatewayUrl, guideMarkdown } from '@/pages/docs/markdown'

const LANGUAGES = ['it', 'en']
const PAGES = new Set(NAV_SECTIONS.flatMap((s) => s.items.map((i) => i.path)))
const md = guideMarkdown((kind) => kind)

describe('usage guides', () => {
  it('exist in every language, each with its title', () => {
    for (const language of LANGUAGES) {
      for (const slug of DOC_SLUGS) {
        expect(GUIDE_SOURCES[`/src/docs/${language}/${slug}.md`], `${language}/${slug}`).toMatch(/^# \S/)
      }
    }
    expect(Object.keys(GUIDE_SOURCES)).toHaveLength(LANGUAGES.length * DOC_SLUGS.length)
  })

  it('write the gateway URL only inside code, where it is never read as Markdown', () => {
    for (const [file, source] of Object.entries(GUIDE_SOURCES)) {
      expect(source, file).not.toMatch(/\{\{(?!gateway_url\}\})/)
      visit(md.parse(fillGatewayUrl(source, 'GATEWAY_URL')), (node) => {
        if (node.type === 'text') expect(String(node.value), file).not.toContain('GATEWAY_URL')
        if (node.type === 'link') expect(String(node.url), file).not.toContain('GATEWAY_URL')
      })
    }
  })

  it('link only to guides, console pages and sections that exist', () => {
    for (const [file, source] of Object.entries(GUIDE_SOURCES)) {
      // A section of the same guide goes by the id of its heading, with the prefix.
      const sections = new Set(toc(md.parse(source)).map((e) => e.id))
      visit(md.parse(source), (node) => {
        if (node.type !== 'link') return
        const url = String(node.url)
        if (url.startsWith('#')) expect(sections.has(decodeURIComponent(url.slice(1))), `${file}: ${url}`).toBe(true)
        else if (url.startsWith('/docs/')) expect(isDocSlug(url.slice('/docs/'.length)), `${file}: ${url}`).toBe(true)
        else if (url.startsWith('/')) expect(url === '/docs' || PAGES.has(url), `${file}: ${url}`).toBe(true)
      })
    }
  })
})
