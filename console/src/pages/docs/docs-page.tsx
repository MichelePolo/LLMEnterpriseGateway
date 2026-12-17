import { toElements } from 'mdlib-pure/adapter'
import { toc } from 'mdlib-pure/headings'
import { createElement, Fragment, useEffect, useMemo, useRef, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { NavLink, useLocation, useNavigate, useParams } from 'react-router'

import { useClientAccess } from '@/api/queries'
import { CopyButton } from '@/components/app/copy-button'
import { MissingGatewayUrl } from '@/components/app/missing-gateway-url'
import { Skeleton } from '@/components/ui/skeleton'
import { DOC_SLUGS, docPath, isDocSlug, type DocSlug } from '@/lib/docs'
import { cn } from '@/lib/utils'
import { NotFoundPage } from '@/pages/not-found-page'

import { fillGatewayUrl, guideMarkdown, guideSource, isCodeBlock, textOf } from './markdown'

/**
 * Typography of the rendered guides: descendant variants on the article, semantic
 * palette only. mdlib-pure writes plain semantic HTML, with no classes of its own.
 */
const ARTICLE = cn(
  'min-w-0 text-sm leading-7',
  '[&_h1]:mb-4 [&_h1]:text-3xl [&_h1]:font-semibold [&_h1]:tracking-tight',
  '[&_h2]:mt-10 [&_h2]:mb-3 [&_h2]:border-b [&_h2]:pb-2 [&_h2]:text-xl [&_h2]:font-semibold [&_h2]:tracking-tight',
  '[&_h3]:mt-8 [&_h3]:mb-2 [&_h3]:text-base [&_h3]:font-semibold',
  '[&_h2]:scroll-mt-20 [&_h3]:scroll-mt-20',
  '[&_p]:my-3 [&_strong]:font-semibold',
  '[&_ul]:my-3 [&_ul]:list-disc [&_ul]:pl-6 [&_ol]:my-3 [&_ol]:list-decimal [&_ol]:pl-6 [&_li]:my-1',
  '[&_a]:text-primary [&_a]:underline-offset-4 [&_a:hover]:underline',
  '[&_:not(pre)>code]:bg-muted [&_:not(pre)>code]:rounded [&_:not(pre)>code]:px-1.5 [&_:not(pre)>code]:py-0.5 [&_:not(pre)>code]:font-mono [&_:not(pre)>code]:text-xs',
  '[&_pre]:bg-muted [&_pre]:overflow-x-auto [&_pre]:rounded-lg [&_pre]:border [&_pre]:p-4 [&_pre]:pr-14 [&_pre]:font-mono [&_pre]:text-xs [&_pre]:leading-6',
  '[&_table]:my-4 [&_table]:w-full [&_table]:border-collapse [&_table]:text-left',
  '[&_th]:border-b [&_th]:px-3 [&_th]:py-2 [&_th]:font-medium [&_td]:border-b [&_td]:px-3 [&_td]:py-2 [&_td]:align-top',
  '[&_blockquote]:text-muted-foreground [&_blockquote]:border-l-2 [&_blockquote]:pl-4',
)

/** The documentation from the header: usage guides with the real gateway URL (ADR-0033). */
export function DocsPage() {
  const { i18n } = useTranslation()
  const { slug } = useParams()
  // The introduction lives at /docs only.
  const current = slug === undefined ? 'index' : slug !== 'index' && isDocSlug(slug) ? slug : null
  if (!current) return <NotFoundPage />
  return <Guide slug={current} language={i18n.resolvedLanguage ?? 'it'} />
}

function Guide({ slug, language }: { slug: DocSlug; language: string }) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const { hash } = useLocation()
  const access = useClientAccess()
  const url = access.data?.gateway_url ?? null
  const placeholder = t('endpoints.placeholder')
  const md = useMemo(() => guideMarkdown((kind) => t(`docs.alert.${kind}`)), [t])

  const { content, entries } = useMemo(() => {
    const root = md.parse(fillGatewayUrl(guideSource(language, slug), url ?? placeholder))
    return {
      entries: toc(root).filter((e) => e.depth === 2),
      content: md.toVNodes(root).map((node, i) =>
        isCodeBlock(node) ? (
          <CodeBlock key={i} text={textOf(node).replace(/\n$/, '')}>
            {toElements([node], createElement, 'react')}
          </CodeBlock>
        ) : (
          <Fragment key={i}>{toElements([node], createElement, 'react')}</Fragment>
        ),
      ),
    }
  }, [md, language, slug, url, placeholder])

  // A new guide starts from the top, or from the section in the address.
  const first = useRef(true)
  useEffect(() => {
    const target = hash ? document.getElementById(decodeURIComponent(hash.slice(1))) : null
    if (target) target.scrollIntoView?.()
    else if (!first.current) window.scrollTo({ top: 0 })
    first.current = false
  }, [slug, hash])

  // Links between guides and to the console pages stay in the app, without a reload.
  const article = useRef<HTMLElement>(null)
  useEffect(() => {
    const el = article.current
    if (!el) return
    const onClick = (e: MouseEvent) => {
      if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return
      const a = (e.target as Element).closest('a')
      const href = a?.getAttribute('href')
      if (!a || !href || a.target || !href.startsWith('/') || href.startsWith('//')) return
      e.preventDefault()
      void navigate(href)
    }
    el.addEventListener('click', onClick)
    return () => el.removeEventListener('click', onClick)
  }, [navigate])

  return (
    <div className="grid gap-8 lg:grid-cols-[12rem_minmax(0,1fr)] xl:grid-cols-[12rem_minmax(0,1fr)_12rem]">
      <nav aria-label={t('docs.guides')} className="lg:sticky lg:top-20 lg:self-start">
        <p className="text-muted-foreground mb-2 px-2 text-xs font-medium tracking-wide uppercase">{t('docs.title')}</p>
        <ul className="grid gap-0.5">
          {DOC_SLUGS.map((s) => (
            <li key={s}>
              <NavLink
                to={docPath(s)}
                end
                className={({ isActive }) =>
                  cn(
                    'block rounded-md px-2 py-1.5 text-sm',
                    isActive ? 'bg-muted text-foreground font-medium' : 'text-muted-foreground hover:bg-muted hover:text-foreground',
                  )
                }
              >
                {t(`docs.guide.${s}`)}
              </NavLink>
            </li>
          ))}
        </ul>
      </nav>
      <div className="grid min-w-0 content-start gap-4">
        {access.data && !url && <MissingGatewayUrl detail={t('docs.missing', { placeholder })} />}
        {/* Always mounted: the click listener above attaches to it once. */}
        <article ref={article} className={ARTICLE} aria-busy={access.isPending}>
          {access.isPending ? <Skeleton className="h-40 w-full" /> : content}
        </article>
      </div>
      {entries.length > 0 && (
        <nav aria-label={t('docs.onThisPage')} className="hidden xl:sticky xl:top-20 xl:block xl:self-start">
          <p className="text-muted-foreground mb-2 text-xs font-medium tracking-wide uppercase">{t('docs.onThisPage')}</p>
          <ul className="grid gap-1.5 text-sm">
            {entries.map((e) => (
              <li key={e.id}>
                <a className="text-muted-foreground hover:text-foreground" href={`#${e.id}`}>
                  {e.text}
                </a>
              </li>
            ))}
          </ul>
        </nav>
      )}
    </div>
  )
}

/** A code block with its copy button: the examples are meant to be pasted. */
function CodeBlock({ text, children }: { text: string; children: ReactNode }) {
  const { t } = useTranslation()
  return (
    <div className="relative my-4">
      {children}
      <div className="absolute top-2 right-2">
        <CopyButton value={text} ariaLabel={t('docs.copyCode')} />
      </div>
    </div>
  )
}
