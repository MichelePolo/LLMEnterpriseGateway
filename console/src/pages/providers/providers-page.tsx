import { Boxes, MoreHorizontal, Pencil, Plus, Server, Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useNavigate } from 'react-router'

import { adminApi, call, etagOf } from '@/api/client'
import { keys, useAllDeployments, useProviders, type Provider } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { HEALTH_TONE } from '@/lib/providers'
import { useAction } from '@/lib/use-action'
import { NoOrganization } from '@/pages/no-organization'

import { ProviderFormDialog } from './provider-form'
import { TrafficCell } from './traffic-cell'

export function ProvidersPage() {
  const { current } = useOrganization()
  if (!current) return <NoOrganization />
  return <Providers orgId={current.organization_id} />
}

function Providers({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const { isOrgAdmin } = useOrganization()
  const navigate = useNavigate()
  const providers = useProviders(orgId)
  const deployments = useAllDeployments(orgId)
  const [editing, setEditing] = useState<Provider | undefined>()
  const [formOpen, setFormOpen] = useState(false)
  const [deleting, setDeleting] = useState<Provider | null>(null)

  const remove = useAction({
    orgId,
    invalidate: [keys.providers(orgId)],
    success: t('providers.deleted'),
    run: async (p: Provider) => {
      const path = { org_id: orgId, provider_id: p.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/providers/{provider_id}', { params: { path } }))
      return call(
        adminApi.DELETE('/organizations/{org_id}/providers/{provider_id}', {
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
      <PageHeader
        title={t('nav.providers')}
        description={t('providers.description')}
        actions={
          isOrgAdmin && (
            <Button onClick={openCreate}>
              <Plus aria-hidden />
              {t('providers.add')}
            </Button>
          )
        }
      />
      <QueryState query={providers}>
        {(list) =>
          list.length === 0 ? (
            <EmptyState
              icon={Server}
              title={t('providers.empty.title')}
              description={t('providers.empty.description')}
              action={
                isOrgAdmin && (
                  <Button onClick={openCreate}>
                    <Plus aria-hidden />
                    {t('providers.add')}
                  </Button>
                )
              }
            />
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t('providers.field.name')}</TableHead>
                  <TableHead>{t('providers.field.family')}</TableHead>
                  <TableHead>{t('providers.field.traffic')}</TableHead>
                  <TableHead>{t('deployments.title')}</TableHead>
                  <TableHead>{t('providers.field.credential')}</TableHead>
                  <TableHead>{t('providers.field.status')}</TableHead>
                  <TableHead className="w-10">
                    <span className="sr-only">{t('common.actions')}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((p) => (
                  <TableRow key={p.id}>
                    <TableCell className="font-medium">
                      <Link className="text-primary underline-offset-4 hover:underline" to={`/providers/${p.id}`}>
                        {p.name}
                      </Link>
                    </TableCell>
                    <TableCell>{t(`family.${p.family}`)}</TableCell>
                    <TableCell className="max-w-72">
                      <TrafficCell traffic={p.traffic} />
                    </TableCell>
                    <TableCell>
                      <DeploymentsCell
                        provider={p}
                        count={deployments.data?.filter((d) => d.provider.id === p.id).length}
                      />
                    </TableCell>
                    <TableCell className="text-muted-foreground font-mono text-xs">
                      {p.credential.configured ? `••••${p.credential.last_four ?? ''}` : t('providers.noCredential')}
                    </TableCell>
                    <TableCell>
                      {p.enabled ? (
                        <StatusBadge tone={HEALTH_TONE[p.health.status]}>{t(`status.${p.health.status}`)}</StatusBadge>
                      ) : (
                        <StatusBadge tone="neutral">{t('common.disabled')}</StatusBadge>
                      )}
                    </TableCell>
                    <TableCell>
                      {isOrgAdmin && (
                        <DropdownMenu>
                          <DropdownMenuTrigger asChild>
                            <Button variant="ghost" size="icon-sm" aria-label={t('common.actionsFor', { name: p.name })}>
                              <MoreHorizontal aria-hidden />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent align="end">
                            <DropdownMenuItem asChild>
                              <Link to={`/providers/${p.id}`}>
                                <Boxes aria-hidden />
                                {t('deployments.title')}
                              </Link>
                            </DropdownMenuItem>
                            <DropdownMenuItem
                              onSelect={() => {
                                setEditing(p)
                                setFormOpen(true)
                              }}
                            >
                              <Pencil aria-hidden />
                              {t('common.edit')}
                            </DropdownMenuItem>
                            <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(p)}>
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
      <ProviderFormDialog
        orgId={orgId}
        provider={editing}
        open={formOpen}
        onOpenChange={setFormOpen}
        // A provider serves nothing until it has a deployment: go straight to that step.
        onCreated={(p) => navigate(`/providers/${p.id}`)}
      />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t('providers.deleteTitle', { name: deleting?.name ?? '' })}
        description={t('providers.deleteDescription')}
        confirmLabel={t('common.delete')}
        onConfirm={() => deleting && remove.mutate(deleting)}
      />
    </>
  )
}

/**
 * How many deployments the provider has, linked to its page. None is flagged: until it
 * has one, no logical model can route to the provider.
 */
function DeploymentsCell({ provider, count }: { provider: Provider; count: number | undefined }) {
  const { t } = useTranslation()
  if (count === undefined) return <span className="text-muted-foreground">—</span>
  return (
    <Link className="text-primary underline-offset-4 hover:underline" to={`/providers/${provider.id}`}>
      {count === 0 && provider.enabled ? (
        <StatusBadge tone="warning">{t('providers.deploymentsNone')}</StatusBadge>
      ) : (
        t('providers.deploymentsCount', { count })
      )}
    </Link>
  )
}
