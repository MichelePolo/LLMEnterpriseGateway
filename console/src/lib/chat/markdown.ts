import { createMarkdown, isSafeUrl, type Markdown } from 'mdlib-pure'
import { gfm } from 'mdlib-pure/gfm'

/** Links a model may write: web pages and mail, nothing the browser would act on. */
const LINK = /^(https?:|mailto:)/i

const allowed = (url: string) => LINK.test(url.trim()) && isSafeUrl(url, 'link')

/** A new tab, and the console's address never sent along. */
const OUTSIDE = { target: '_blank', rel: 'noreferrer noopener' }

const short = (s: string) => (s.length > 80 ? `${s.slice(0, 79)}…` : s)

/**
 * The renderer of model output (ADR-0036). What a model writes is untrusted, as an
 * attachment may have told it what to write:
 * - raw HTML stays off and the output is React elements, never innerHTML;
 * - links only to web pages and mail, opened in a new tab without Referer; any other
 *   link stays as its text;
 * - images are never loaded: an image fetched by itself could carry data out in its
 *   address, so it becomes a link the user may choose to open;
 * - no footnotes: their ids would clash between messages on the same page.
 */
export function chatMarkdown(): Markdown {
  return createMarkdown({
    plugins: [
      ...gfm({ footnotes: false }),
      {
        name: 'lgw-chat-links',
        render: {
          link: (node, r) => {
            const url = String(node.url ?? '')
            return allowed(url)
              ? r.h('a', { href: r.url(url, 'link'), ...OUTSIDE }, ...r.children(node))
              : r.h('span', {}, ...r.children(node))
          },
          image: (node, r) => {
            const url = String(node.url ?? '')
            const label = `🖼 ${short(String(node.alt ?? '') || url)}`
            return allowed(url) ? r.h('a', { href: r.url(url, 'link'), ...OUTSIDE }, label) : r.h('span', {}, label)
          },
        },
      },
    ],
    allowUrl: (url, kind) => kind === 'link' && allowed(url),
  })
}
