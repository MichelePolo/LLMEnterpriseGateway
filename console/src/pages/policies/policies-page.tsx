import { useQuery } from '@tanstack/react-query'
import { MoreHorizontal, Pencil, Plus, Power, ShieldBan, ShieldCheck, Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { adminApi, call, etagOf, fetchAll } from '@/api/client'
import { useOrganization } from '@/auth/organization'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { MERGE_PATCH } from '@/lib/merge-patch'
import { useAction } from '@/lib/use-action'
import { NoOrganization } from '@/pages/no-organization'

import { PolicyEditorDialog, policyKeys, type AccessPolicy } from './policy-editor'

export function PoliciesPage() {
  const { current, isOrgAdmin } = useOrganization()
  const { t } = useTranslation()
  if (!current) return <NoOrganization />
  if (!isOrgAdmin)
    return (
      <>
        <PageHeader title={t('nav.policies')} description={t('policies.description')} />
        <EmptyState icon={ShieldBan} title={t('policies.adminOnly.title')} description={t('policies.adminOnly.description')} />
      </>
    )
  return <Policies orgId={current.organization_id} />
}

function Policies({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const policies = useQuery({
    queryKey: policyKeys.list(orgId),
    queryFn: () =>
      fetchAll<AccessPolicy>((cursor) =>
        call(adminApi.GET('/organizations/{org_id}/policies', { params: { path: { org_id: orgId }, query: { limit: 200, cursor } } })),
      ),
  })
  const [editing, setEditing] = useState<AccessPolicy | undefined>()
  const [editorOpen, setEditorOpen] = useState(false)
  const [deleting, setDeleting] = useState<AccessPolicy | null>(null)
  const names = new Map((policies.data ?? []).map((p) => [p.id, p.name]))

  const withEtag = async (p: AccessPolicy) => {
    const path = { org_id: orgId, policy_id: p.id }
    const cur = await call(adminApi.GET('/organizations/{org_id}/policies/{policy_id}', { params: { path } }))
    return { path, header: { 'If-Match': etagOf(cur.response) } }
  }
  const toggle = useAction({
    orgId,
    invalidate: [policyKeys.list(orgId)],
    success: t('policies.updated'),
    run: async (p: AccessPolicy) =>
      call(
        adminApi.PATCH('/organizations/{org_id}/policies/{policy_id}', {
          params: await withEtag(p),
          body: { enabled: !p.enabled },
          headers: MERGE_PATCH,
        }),
      ),
  })
  const remove = useAction({
    orgId,
    invalidate: [policyKeys.list(orgId)],
    success: t('policies.deleted'),
    run: async (p: AccessPolicy) => call(adminApi.DELETE('/organizations/{org_id}/policies/{policy_id}', { params: await withEtag(p) })),
  })
  const open = (p?: AccessPolicy) => {
    setEditing(p)
    setEditorOpen(true)
  }
  const addButton = (
    <Button onClick={() => open()}>
      <Plus aria-hidden />
      {t('policies.add')}
    </Button>
  )

  return (
    <>
      <PageHeader title={t('nav.policies')} description={t('policies.description')} actions={addButton} />
      <QueryState query={policies}>
        {(list) =>
          list.length === 0 ? (
            <EmptyState icon={ShieldCheck} title={t('policies.empty.title')} description={t('policies.empty.description')} action={addButton} />
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t('policies.field.name')}</TableHead>
                  <TableHead>{t('policies.field.rules')}</TableHead>
                  <TableHead>{t('providers.field.status')}</TableHead>
                  <TableHead className="w-10">
                    <span className="sr-only">{t('common.actions')}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((p) => (
                  <TableRow key={p.id}>
                    <TableCell>
                      <button type="button" className="text-left font-medium underline-offset-2 hover:underline" onClick={() => open(p)}>
                        {p.name}
                      </button>
                      {p.description && <div className="text-muted-foreground text-xs">{p.description}</div>}
                      <div className="text-muted-foreground font-mono text-xs">{p.id}</div>
                    </TableCell>
                    <TableCell className="text-sm">
                      {p.valid ? t('policies.rules', { count: p.rules ?? 0 }) : <StatusBadge tone="warning">{t('policies.invalid')}</StatusBadge>}
                    </TableCell>
                    <TableCell>
                      <StatusBadge tone={p.enabled ? 'success' : 'neutral'}>{p.enabled ? t('common.enabled') : t('common.disabled')}</StatusBadge>
                    </TableCell>
                    <TableCell>
                      <DropdownMenu>
                        <DropdownMenuTrigger asChild>
                          <Button variant="ghost" size="icon-sm" aria-label={t('common.actionsFor', { name: p.name })}>
                            <MoreHorizontal aria-hidden />
                          </Button>
                        </DropdownMenuTrigger>
                        <DropdownMenuContent align="end">
                          <DropdownMenuItem onSelect={() => open(p)}>
                            <Pencil aria-hidden />
                            {t('common.edit')}
                          </DropdownMenuItem>
                          <DropdownMenuItem onSelect={() => toggle.mutate(p)}>
                            <Power aria-hidden />
                            {p.enabled ? t('policies.disable') : t('policies.enable')}
                          </DropdownMenuItem>
                          <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(p)}>
                            <Trash2 aria-hidden />
                            {t('common.delete')}
                          </DropdownMenuItem>
                        </DropdownMenuContent>
                      </DropdownMenu>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )
        }
      </QueryState>
      <PolicyEditorDialog orgId={orgId} policy={editing} names={names} open={editorOpen} onOpenChange={setEditorOpen} />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t('policies.deleteTitle', { name: deleting?.name ?? '' })}
        description={t('policies.deleteDescription')}
        confirmLabel={t('common.delete')}
        onConfirm={() => deleting && remove.mutate(deleting)}
      />
    </>
  )
}
