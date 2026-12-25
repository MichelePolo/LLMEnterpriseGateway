import { useQuery } from '@tanstack/react-query'
import { ArrowLeft, Boxes, Info, MoreHorizontal, Pencil, Plus, Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useParams } from 'react-router'

import { adminApi, call, etagOf } from '@/api/client'
import { keys, useDeployments, type Deployment } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { BOOLEAN_CAPABILITIES } from '@/lib/capabilities'
import { useAction } from '@/lib/use-action'
import { NoOrganization } from '@/pages/no-organization'

import { CapabilityTests } from './capability-tests'
import { DeploymentFormDialog } from './deployment-form'
import { HealthDetails } from './health'
import { TrafficCell } from './traffic-cell'
import { ProviderFormDialog } from './provider-form'

export function ProviderDetailPage() {
  const { current } = useOrganization()
  const { providerId = '' } = useParams()
  if (!current) return <NoOrganization />
  return <ProviderDetail orgId={current.organization_id} providerId={providerId} />
}

function ProviderDetail({ orgId, providerId }: { orgId: string; providerId: string }) {
  const { t, i18n } = useTranslation()
  const { isOrgAdmin } = useOrganization()
  const tokens = (n: number | null | undefined) =>
    n ? new Intl.NumberFormat(i18n.language).format(n) : t('deployments.contextUnknown')
  const provider = useQuery({
    queryKey: [...keys.providers(orgId), providerId],
    queryFn: async () =>
      (
        await call(
          adminApi.GET('/organizations/{org_id}/providers/{provider_id}', {
            params: { path: { org_id: orgId, provider_id: providerId } },
          }),
        )
      ).data,
  })
  const deployments = useDeployments(orgId, providerId)
  const [editProvider, setEditProvider] = useState(false)
  const [editing, setEditing] = useState<Deployment | undefined>()
  const [formOpen, setFormOpen] = useState(false)
  const [deleting, setDeleting] = useState<Deployment | null>(null)

  const remove = useAction({
    orgId,
    invalidate: [keys.deployments(orgId, providerId), keys.models(orgId)],
    success: t('deployments.deleted'),
    run: async (d: Deployment) => {
      const path = { org_id: orgId, provider_id: providerId, deployment_id: d.id }
      const cur = await call(
        adminApi.GET('/organizations/{org_id}/providers/{provider_id}/deployments/{deployment_id}', { params: { path } }),
      )
      return call(
        adminApi.DELETE('/organizations/{org_id}/providers/{provider_id}/deployments/{deployment_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
        }),
      )
    },
  })

  const openCreate = () => {
    setEditing(undefined)
    setFormOpen(true)
  }

  return (
    <>
      <Button asChild variant="ghost" size="sm" className="-ml-2 w-fit">
        <Link to="/providers">
          <ArrowLeft aria-hidden />
          {t('nav.providers')}
        </Link>
      </Button>
      <QueryState query={provider} rows={2}>
        {(p) => (
          <>
            <PageHeader
              title={p.name}
              description={t(`family.${p.family}`)}
              actions={
                isOrgAdmin && (
                  <Button variant="outline" onClick={() => setEditProvider(true)}>
                    <Pencil aria-hidden />
                    {t('common.edit')}
                  </Button>
                )
              }
            />
            <Card size="sm">
              <CardContent>
                <dl className="grid gap-x-6 gap-y-2 text-sm sm:grid-cols-[auto_1fr]">
                  <dt className="text-muted-foreground">{t('providers.field.traffic')}</dt>
                  <dd>
                    <TrafficCell traffic={p.traffic} />
                  </dd>
                  {p.traffic.via === 'direct' && (
                    <>
                      <dt className="text-muted-foreground">{t('providers.field.onPremises')}</dt>
                      <dd>{p.on_premises ? t('providers.onPremises.yes') : t('providers.onPremises.no')}</dd>
                      <dt className="text-muted-foreground">{t('providers.field.defaultContextWindow')}</dt>
                      <dd>{tokens(p.default_context_window)}</dd>
                    </>
                  )}
                  <dt className="text-muted-foreground">{t('providers.field.credential')}</dt>
                  <dd className="font-mono text-xs">
                    {p.credential.configured ? `••••${p.credential.last_four ?? ''}` : t('providers.noCredential')}
                  </dd>
                  <dt className="text-muted-foreground">{t('providers.field.status')}</dt>
                  <dd>
                    <HealthDetails provider={p} />
                  </dd>
                </dl>
              </CardContent>
            </Card>
            {p.traffic.via === 'bifrost' && (
              <Alert variant={p.credential.configured ? 'info' : 'warning'}>
                <Info aria-hidden />
                <AlertDescription>
                  {t(p.credential.configured ? 'providers.bifrostNote' : 'providers.bifrostNoCredential')}
                </AlertDescription>
              </Alert>
            )}
            <ProviderFormDialog orgId={orgId} provider={p} open={editProvider} onOpenChange={setEditProvider} />
          </>
        )}
      </QueryState>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 className="text-lg font-semibold">{t('deployments.title')}</h2>
          <p className="text-muted-foreground text-sm">{t('deployments.description')}</p>
        </div>
        {isOrgAdmin && (
          <Button onClick={openCreate}>
            <Plus aria-hidden />
            {t('deployments.add')}
          </Button>
        )}
      </div>
      <QueryState query={deployments}>
        {(list) =>
          list.length === 0 ? (
            <EmptyState
              icon={Boxes}
              title={t('deployments.empty.title')}
              description={t('deployments.empty.description')}
              action={
                isOrgAdmin && (
                  <Button onClick={openCreate}>
                    <Plus aria-hidden />
                    {t('deployments.add')}
                  </Button>
                )
              }
            />
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t('deployments.field.name')}</TableHead>
                  <TableHead>{t('deployments.field.upstreamModel')}</TableHead>
                  <TableHead>{t('deployments.form.capabilities')}</TableHead>
                  <TableHead>{t('deployments.field.context')}</TableHead>
                  <TableHead>{t('providers.field.status')}</TableHead>
                  <TableHead className="w-10">
                    <span className="sr-only">{t('common.actions')}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((d) => (
                  <TableRow key={d.id}>
                    <TableCell className="font-medium">
                      <span className="flex flex-wrap items-center gap-2">
                        {d.name}
                        {d.remote_execution && <StatusBadge tone="warning">{t('deployments.remoteBadge')}</StatusBadge>}
                      </span>
                    </TableCell>
                    <TableCell className="font-mono text-xs">{d.upstream_model}</TableCell>
                    <TableCell>
                      <div className="flex flex-wrap gap-1">
                        {BOOLEAN_CAPABILITIES.filter((c) => d.capabilities[c]).map((c) => (
                          <StatusBadge key={c} tone="info">
                            {t(`capability.${c}`)}
                          </StatusBadge>
                        ))}
                      </div>
                    </TableCell>
                    <TableCell className="tabular-nums">{tokens(d.capabilities.context_window)}</TableCell>
                    <TableCell>
                      <StatusBadge tone={d.enabled ? 'success' : 'neutral'}>
                        {d.enabled ? t('common.enabled') : t('common.disabled')}
                      </StatusBadge>
                    </TableCell>
                    <TableCell>
                      {isOrgAdmin && (
                        <DropdownMenu>
                          <DropdownMenuTrigger asChild>
                            <Button variant="ghost" size="icon-sm" aria-label={t('common.actionsFor', { name: d.name })}>
                              <MoreHorizontal aria-hidden />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent align="end">
                            <DropdownMenuItem
                              onSelect={() => {
                                setEditing(d)
                                setFormOpen(true)
                              }}
                            >
                              <Pencil aria-hidden />
                              {t('common.edit')}
                            </DropdownMenuItem>
                            <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(d)}>
                              <Trash2 aria-hidden />
                              {t('common.delete')}
                            </DropdownMenuItem>
                          </DropdownMenuContent>
                        </DropdownMenu>
                      )}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )
        }
      </QueryState>
      {deployments.data && deployments.data.length > 0 && (
        <CapabilityTests orgId={orgId} providerId={providerId} deployments={deployments.data} isOrgAdmin={isOrgAdmin} />
      )}
      <DeploymentFormDialog
        orgId={orgId}
        providerId={providerId}
        provider={{
          family: provider.data?.family,
          defaults: provider.data?.capability_defaults,
          via: provider.data?.traffic.via,
          defaultContextWindow: provider.data?.default_context_window,
        }}
        deployment={editing}
        open={formOpen}
        onOpenChange={setFormOpen}
      />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t('deployments.deleteTitle', { name: deleting?.name ?? '' })}
        description={t('deployments.deleteDescription')}
        confirmLabel={t('common.delete')}
        onConfirm={() => deleting && remove.mutate(deleting)}
      />
    </>
  )
}
