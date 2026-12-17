import { BookOpen } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'

import { useClientAccess } from '@/api/queries'
import { Address } from '@/components/app/address'
import { MissingGatewayUrl } from '@/components/app/missing-gateway-url'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { Card, CardContent, CardDescription, CardFooter, CardHeader, CardTitle } from '@/components/ui/card'
import { docPath } from '@/lib/docs'
import { USE_CASES, type UseCase } from '@/lib/endpoints'

const linkClass = 'text-primary inline-flex items-center gap-1.5 underline-offset-4 hover:underline'

/**
 * The addresses software and agents call, grouped by use case, each with its own copy
 * button (ADR-0033). Every signed-in user sees it: whoever holds a key needs them.
 */
export function EndpointsPage() {
  const { t } = useTranslation()
  const access = useClientAccess()
  return (
    <>
      <PageHeader title={t('nav.endpoints')} description={t('endpoints.description')} />
      <QueryState query={access} rows={4}>
        {(data) => {
          const url = data.gateway_url ?? null
          const prefix = url ?? t('endpoints.placeholder')
          return (
            <>
              <GatewayCard url={url} />
              {USE_CASES.map((useCase) => (
                <UseCaseCard key={useCase.key} useCase={useCase} prefix={prefix} />
              ))}
            </>
          )
        }}
      </QueryState>
    </>
  )
}

function GatewayCard({ url }: { url: string | null }) {
  const { t } = useTranslation()
  const key = t('endpoints.gateway.keyPlaceholder')
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('endpoints.gateway.title')}</CardTitle>
        <CardDescription>{t('endpoints.gateway.description')}</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {url ? (
          <Address value={url} copyLabel={t('endpoints.gateway.copy')} />
        ) : (
          <MissingGatewayUrl detail={t('endpoints.missing.detail', { placeholder: t('endpoints.placeholder') })} />
        )}
        <div className="grid gap-1.5 text-sm">
          <p className="text-muted-foreground">{t('endpoints.gateway.auth')}</p>
          <ul className="flex flex-wrap gap-2">
            {[`Authorization: Bearer ${key}`, `x-api-key: ${key}`].map((header) => (
              <li key={header}>
                <code className="bg-muted rounded-md px-2 py-1 font-mono text-xs">{header}</code>
              </li>
            ))}
          </ul>
        </div>
      </CardContent>
    </Card>
  )
}

function UseCaseCard({ useCase, prefix }: { useCase: UseCase; prefix: string }) {
  const { t } = useTranslation()
  const { key } = useCase
  return (
    <Card>
      <CardHeader>
        <CardTitle role="heading" aria-level={2}>
          {t(`endpoints.useCase.${key}.title`)}
        </CardTitle>
        <CardDescription>{t(`endpoints.useCase.${key}.description`)}</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        <div className="grid gap-1.5">
          <p className="text-sm font-medium">{t('endpoints.base')}</p>
          <Address value={`${prefix}${useCase.base}`} copyLabel={t('endpoints.copyBase', { name: t(`endpoints.useCase.${key}.title`) })} />
          <p className="text-muted-foreground text-xs">{t(`endpoints.useCase.${key}.base`)}</p>
        </div>
        <div className="grid gap-1.5">
          <p className="text-sm font-medium">{t('endpoints.list')}</p>
          <ul className="grid gap-3">
            {useCase.endpoints.map((e) => (
              <li key={`${e.method} ${e.path}`} className="grid gap-1">
                <Address
                  method={e.method}
                  value={`${prefix}${e.path}`}
                  copyLabel={t('endpoints.copyEndpoint', { endpoint: `${e.method.toUpperCase()} ${e.path}` })}
                />
                <p className="text-muted-foreground pl-14 text-xs">{t(`endpoints.operation.${e.operation}`)}</p>
              </li>
            ))}
          </ul>
        </div>
      </CardContent>
      <CardFooter className="flex flex-wrap gap-x-5 gap-y-2 text-sm">
        {useCase.guides.map((slug) => (
          <Link key={slug} className={linkClass} to={docPath(slug)}>
            <BookOpen aria-hidden className="size-4" />
            {t(`docs.guide.${slug}`)}
          </Link>
        ))}
      </CardFooter>
    </Card>
  )
}
