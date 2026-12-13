import { Boxes, MoreHorizontal, Pencil, Plus, Trash2, TriangleAlert } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { adminApi, call, etagOf } from '@/api/client'
import { keys, useAllDeployments, useModels, type LogicalModel } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { useAction } from '@/lib/use-action'
import { NoOrganization } from '@/pages/no-organization'

import { ModelFormDialog } from './model-form'
import { PriceListsSection } from './price-lists'

export function ModelsPage() {
  const { current } = useOrganization()
  if (!current) return <NoOrganization />
  return <Models orgId={current.organization_id} />
}

function Models({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const { isOrgAdmin } = useOrganization()
  const models = useModels(orgId)
  const deployments = useAllDeployments(orgId)
  const [editing, setEditing] = useState<LogicalModel | undefined>()
  const [formOpen, setFormOpen] = useState(false)
  const [deleting, setDeleting] = useState<LogicalModel | null>(null)
  const byId = new Map((deployments.data ?? []).map((d) => [d.id, d]))

  const remove = useAction({
    orgId,
    invalidate: [keys.models(orgId)],
    success: t('models.deleted'),
    run: async (m: LogicalModel) => {
      const path = { org_id: orgId, model_id: m.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/models/{model_id}', { params: { path } }))
      return call(
        adminApi.DELETE('/organizations/{org_id}/models/{model_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
        }),
      )
    },
  })
  const openCreate = () => {
    setEditing(undefined)
    setFormOpen(true)
  }
  const addButton = isOrgAdmin && (
    <Button onClick={openCreate}>
      <Plus aria-hidden />
      {t('models.add')}
    </Button>
  )

  return (
    <>
      <PageHeader title={t('nav.models')} description={t('models.description')} actions={addButton} />
      <QueryState query={models}>
        {(list) =>
          list.length === 0 ? (
            <EmptyState icon={Boxes} title={t('models.empty.title')} description={t('models.empty.description')} action={addButton} />
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t('models.field.name')}</TableHead>
                  <TableHead>{t('models.form.targets')}</TableHead>
                  <TableHead>{t('providers.field.status')}</TableHead>
                  <TableHead className="w-10">
                    <span className="sr-only">{t('common.actions')}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((m) => (
                  <TableRow key={m.id}>
                    <TableCell>
                      <div className="font-mono text-sm font-medium">{m.name}</div>
                      {m.display_name && <div className="text-muted-foreground text-xs">{m.display_name}</div>}
                    </TableCell>
                    <TableCell className="text-sm">
                      <ol className="grid gap-0.5">
                        {[...m.route.targets]
                          .sort((a, b) => (a.priority ?? 0) - (b.priority ?? 0))
                          .map((target, i) => {
                            const d = byId.get(target.deployment_id)
                            return (
                              <li key={target.deployment_id} className="truncate">
                                <span className="text-muted-foreground tabular-nums">{i + 1}.</span>{' '}
                                {d ? `${d.provider.name} · ${d.name}` : <span className="font-mono text-xs">{target.deployment_id}</span>}
                              </li>
                            )
                          })}
                      </ol>
                    </TableCell>
                    <TableCell>
                      <div className="flex items-center gap-1.5">
                        <StatusBadge tone={m.enabled ? 'success' : 'neutral'}>
                          {m.enabled ? t('common.enabled') : t('common.disabled')}
                        </StatusBadge>
                        {m.warnings && m.warnings.length > 0 && (
                          <Tooltip>
                            <TooltipTrigger asChild>
                              <span tabIndex={0} aria-label={t('models.warnings')}>
                                <TriangleAlert aria-hidden className="text-warning-subtle-foreground size-4" />
                              </span>
                            </TooltipTrigger>
                            <TooltipContent>
                              <ul>
                                {m.warnings.map((w) => (
                                  <li key={w}>{w}</li>
                                ))}
                              </ul>
                            </TooltipContent>
                          </Tooltip>
                        )}
                      </div>
                    </TableCell>
                    <TableCell>
                      {isOrgAdmin && (
                        <DropdownMenu>
                          <DropdownMenuTrigger asChild>
                            <Button variant="ghost" size="icon-sm" aria-label={t('common.actionsFor', { name: m.name })}>
                              <MoreHorizontal aria-hidden />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent align="end">
                            <DropdownMenuItem
                              onSelect={() => {
                                setEditing(m)
                                setFormOpen(true)
                              }}
                            >
                              <Pencil aria-hidden />
                              {t('common.edit')}
                            </DropdownMenuItem>
                            <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(m)}>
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
      {isOrgAdmin && <PriceListsSection orgId={orgId} />}
      <ModelFormDialog orgId={orgId} model={editing} open={formOpen} onOpenChange={setFormOpen} />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t('models.deleteTitle', { name: deleting?.name ?? '' })}
        description={t('models.deleteDescription')}
        confirmLabel={t('common.delete')}
        onConfirm={() => deleting && remove.mutate(deleting)}
      />
    </>
  )
}
