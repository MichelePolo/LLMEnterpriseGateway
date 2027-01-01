import { Boxes, KeyRound, RadioTower, Server } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'

import { useConfigVersions, useModels, usePropagation, useProviders } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatCard } from '@/components/app/stat-card'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useFormat } from '@/lib/format'
import { useResourceName } from '@/lib/resources'

export function OverviewPage() {
  const { t } = useTranslation()
  const { current } = useOrganization()
  return (
    <>
      <PageHeader title={t('overview.title')} description={t('overview.description')} />
      {current ? (
        <OrganizationOverview orgId={current.organization_id} />
      ) : (
        <EmptyState icon={Server} title={t('org.none.title')} description={t('org.none.description')} />
      )}
    </>
  )
}

function OrganizationOverview({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const { isOrgAdmin } = useOrganization()
  const fmt = useFormat()
  const resourceName = useResourceName()
  const providers = useProviders(orgId)
  const models = useModels(orgId)
  const propagation = usePropagation(orgId)
  const versions = useConfigVersions(orgId, 8)

  const enabledProviders = providers.data?.filter((p) => p.enabled) ?? []
  const healthy = enabledProviders.filter((p) => p.health.status === 'healthy').length
  const troubled = enabledProviders.filter((p) => p.health.status === 'degraded' || p.health.status === 'down').length
  const enabledModels = models.data?.filter((m) => m.enabled).length ?? 0
  const p = propagation.data
  const allApplied = p && p.nodes_total > 0 && p.nodes_applied >= p.nodes_total

  const empty = providers.data?.length === 0
  return (
    <>
      {empty && (
        <Card>
          <CardHeader>
            <CardTitle>{t('overview.start.title')}</CardTitle>
            <CardDescription>{t('overview.start.description')}</CardDescription>
          </CardHeader>
          <CardContent>
            <ol className="text-muted-foreground mb-4 list-decimal space-y-1 pl-5 text-sm">
              <li>{t('overview.start.provider')}</li>
              <li>{t('overview.start.deployment')}</li>
              <li>{t('overview.start.model')}</li>
              <li>{t('overview.start.key')}</li>
            </ol>
            <Button asChild>
              <Link to="/providers">{t('overview.start.cta')}</Link>
            </Button>
          </CardContent>
        </Card>
      )}
      <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <StatCard
          label={t('overview.controlPlane')}
          icon={Server}
          value={<StatusBadge tone="success">{t('status.healthy')}</StatusBadge>}
          footer={t('overview.controlPlaneHint')}
        />
        <StatCard
          label={t('overview.providers')}
          icon={Server}
          value={providers.data ? providers.data.length : '—'}
          footer={
            providers.data
              ? [
                  t('overview.providersHealthy', { count: healthy }),
                  ...(troubled ? [t('overview.providersTroubled', { count: troubled })] : []),
                ].join(' · ')
              : undefined
          }
        />
        <StatCard
          label={t('overview.models')}
          icon={Boxes}
          value={models.data ? models.data.length : '—'}
          footer={models.data ? t('overview.modelsEnabled', { count: enabledModels }) : undefined}
        />
        <StatCard
          label={t('overview.nodes')}
          icon={RadioTower}
          value={
            p ? (
              p.nodes_total === 0 ? (
                <StatusBadge tone="neutral">{t('overview.noNodes')}</StatusBadge>
              ) : (
                <StatusBadge tone={allApplied ? 'success' : 'warning'}>
                  {p.nodes_applied}/{p.nodes_total}
                </StatusBadge>
              )
            ) : (
              '—'
            )
          }
          footer={p ? t('overview.nodesVersion', { version: p.version }) : undefined}
        />
      </div>
      <Card>
        <CardHeader>
          <CardTitle>{t('overview.versions.title')}</CardTitle>
          <CardDescription>{t('overview.versions.description')}</CardDescription>
          {isOrgAdmin && (
            <CardAction>
              <Button asChild variant="outline" size="sm">
                <Link to="/versions">{t('overview.versions.all')}</Link>
              </Button>
            </CardAction>
          )}
        </CardHeader>
        <CardContent>
          <QueryState query={versions}>
            {(list) =>
              list.length === 0 ? (
                <p className="text-muted-foreground text-sm">{t('overview.versions.empty')}</p>
              ) : (
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead>{t('overview.versions.version')}</TableHead>
                      <TableHead>{t('overview.versions.when')}</TableHead>
                      <TableHead>{t('overview.versions.author')}</TableHead>
                      <TableHead>{t('overview.versions.changes')}</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {list.map((v) => (
                      <TableRow key={v.version}>
                        <TableCell className="font-mono">{v.version}</TableCell>
                        <TableCell title={fmt.dateTime(v.created_at)}>{fmt.relative(v.created_at)}</TableCell>
                        <TableCell>{v.author.email ?? t(`actor.${v.author.type}`)}</TableCell>
                        <TableCell className="text-muted-foreground">
                          {v.changes
                            .map((c) => t('overview.versions.change', { action: t(`change.${c.action}`), type: resourceName(c.resource_type) }))
                            .join(', ')}
                          {v.reason && <span className="block text-xs italic">{v.reason}</span>}
                        </TableCell>
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
              )
            }
          </QueryState>
        </CardContent>
      </Card>
      <p className="text-muted-foreground flex items-center gap-1.5 text-xs">
        <KeyRound aria-hidden className="size-3.5" />
        {t('overview.usageLater')}
      </p>
    </>
  )
}
