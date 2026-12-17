import { TriangleAlert } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'

import { useMe } from '@/auth/session'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'

/**
 * The gateway URL is not set (ADR-0033). It is an installation setting: its
 * administrator gets the way to set it, everyone else whom to ask. `detail` says
 * what the page shows in its place.
 */
export function MissingGatewayUrl({ detail }: { detail?: string }) {
  const { t } = useTranslation()
  const me = useMe()
  return (
    <Alert variant="warning">
      <TriangleAlert aria-hidden />
      <AlertTitle>{t('endpoints.missing.title')}</AlertTitle>
      <AlertDescription>
        {detail && <p>{detail}</p>}
        {me.installation_admin ? (
          <p>
            {t('endpoints.missing.admin')}{' '}
            <Link className="font-medium underline underline-offset-4" to="/settings">
              {t('endpoints.missing.link')}
            </Link>
          </p>
        ) : (
          <p>{t('endpoints.missing.ask')}</p>
        )}
      </AlertDescription>
    </Alert>
  )
}
