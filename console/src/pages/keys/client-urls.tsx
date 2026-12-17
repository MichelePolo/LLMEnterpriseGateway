import { ExternalLink } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'

import { useClientAccess } from '@/api/queries'
import { Address } from '@/components/app/address'
import { CLIENT_BASES } from '@/lib/endpoints'

/**
 * Where to point the clients, shown next to a newly created key (ADR-0033): only the
 * URLs, never configuration blocks with the key in them. The link opens the Endpoint
 * page in a new tab, so the key shown once stays on screen.
 */
export function ClientUrls() {
  const { t } = useTranslation()
  const access = useClientAccess()
  const url = access.data?.gateway_url
  return (
    <section className="grid gap-3" aria-labelledby="client-urls-title">
      <h3 id="client-urls-title" className="text-sm font-medium">
        {t('keys.clientUrls.title')}
      </h3>
      {url ? (
        <ul className="grid gap-3">
          {CLIENT_BASES.map(({ key, base }) => (
            <li key={key} className="grid gap-1">
              <span className="text-muted-foreground text-xs">{t(`keys.clientUrls.${key}`)}</span>
              <Address value={`${url}${base}`} copyLabel={t('keys.clientUrls.copy', { client: t(`keys.clientUrls.${key}`) })} />
            </li>
          ))}
        </ul>
      ) : (
        access.data && <p className="text-muted-foreground text-sm">{t('keys.clientUrls.missing')}</p>
      )}
      <Link
        className="text-primary inline-flex w-fit items-center gap-1.5 text-sm underline-offset-4 hover:underline"
        to="/endpoints"
        target="_blank"
        rel="noopener"
      >
        {t('keys.clientUrls.all')}
        <ExternalLink aria-hidden className="size-3.5" />
        <span className="sr-only">{t('common.newTab')}</span>
      </Link>
    </section>
  )
}
