import { MoreHorizontal, Pencil, Plus, ShieldBan, Trash2, Wrench } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useNavigate } from 'react-router'

import { adminApi, call, etagOf } from '@/api/client'
import { keys, useMcpServers, type McpServer } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useAction } from '@/lib/use-action'
import { NoOrganization } from '@/pages/no-organization'

import { ElementCounts, ProjectsLabel, ReadStatus } from './mcp-badges'
import { McpServerFormDialog } from './mcp-server-form'

export function McpServersPage() {
  const { current, isOrgAdmin } = useOrganization()
  if (!current) return <NoOrganization />
  if (!isOrgAdmin) return <McpAdminOnly />
  return <McpServers orgId={current.organization_id} />
}

/** Only the administrators of the organization may read the servers. */
export function McpAdminOnly() {
  const { t } = useTranslation()
  return (
    <>
      <PageHeader title={t('nav.mcpServers')} description={t('mcp.description')} />
      <EmptyState icon={ShieldBan} title={t('mcp.adminOnly.title')} description={t('mcp.adminOnly.description')} />
    </>
  )
}

function McpServers({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const servers = useMcpServers(orgId)
  const [editing, setEditing] = useState<McpServer | undefined>()
  const [formOpen, setFormOpen] = useState(false)
  const [deleting, setDeleting] = useState<McpServer | null>(null)

  const remove = useAction({
    orgId,
    invalidate: [keys.mcpServers(orgId)],
    success: t('mcp.deleted'),
    run: async (s: McpServer) => {
      const path = { org_id: orgId, mcp_server_id: s.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/mcp-servers/{mcp_server_id}', { params: { path } }))
      return call(
        adminApi.DELETE('/organizations/{org_id}/mcp-servers/{mcp_server_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
        }),
      )
    },
  })
  const openForm = (server?: McpServer) => {
    setEditing(server)
    setFormOpen(true)
  }
  const add = (
    <Button onClick={() => openForm()}>
      <Plus aria-hidden />
      {t('mcp.add')}
    </Button>
  )

  return (
    <>
      <PageHeader title={t('nav.mcpServers')} description={t('mcp.description')} actions={add} />
      <QueryState query={servers}>
        {(list) =>
          list.length === 0 ? (
            <EmptyState icon={Wrench} title={t('mcp.empty.title')} description={t('mcp.empty.description')} action={add} />
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t('mcp.field.name')}</TableHead>
                  <TableHead>{t('mcp.field.onPremises')}</TableHead>
                  <TableHead>{t('mcp.field.projects')}</TableHead>
                  <TableHead>{t('mcp.field.elements')}</TableHead>
                  <TableHead>{t('mcp.field.lastRead')}</TableHead>
                  <TableHead>{t('mcp.field.status')}</TableHead>
                  <TableHead className="w-10">
                    <span className="sr-only">{t('common.actions')}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((s) => (
                  <TableRow key={s.id}>
                    <TableCell className="max-w-72">
                      <Link className="text-primary font-medium underline-offset-4 hover:underline" to={`/mcp-servers/${s.id}`}>
                        {s.name}
                      </Link>
                      <div className="text-muted-foreground truncate font-mono text-xs" title={s.url}>
                        {s.url}
                      </div>
                    </TableCell>
                    <TableCell>{s.on_premises ? t('providers.onPremises.yes') : t('providers.onPremises.no')}</TableCell>
                    <TableCell>
                      <ProjectsLabel server={s} />
                    </TableCell>
                    <TableCell>
                      <ElementCounts elements={s.elements} />
                    </TableCell>
                    <TableCell>
                      <ReadStatus read={s.last_read} />
                    </TableCell>
                    <TableCell>
                      <StatusBadge tone={s.enabled ? 'success' : 'neutral'}>{s.enabled ? t('common.enabled') : t('common.disabled')}</StatusBadge>
                    </TableCell>
                    <TableCell>
                      <DropdownMenu>
                        <DropdownMenuTrigger asChild>
                          <Button variant="ghost" size="icon-sm" aria-label={t('common.actionsFor', { name: s.name })}>
                            <MoreHorizontal aria-hidden />
                          </Button>
                        </DropdownMenuTrigger>
                        <DropdownMenuContent align="end">
                          <DropdownMenuItem onSelect={() => openForm(s)}>
                            <Pencil aria-hidden />
                            {t('common.edit')}
                          </DropdownMenuItem>
                          <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(s)}>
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
      <McpServerFormDialog
        orgId={orgId}
        server={editing}
        open={formOpen}
        onOpenChange={setFormOpen}
        // A new server shows nothing to the clients until its catalog is approved.
        onCreated={(s) => navigate(`/mcp-servers/${s.id}`)}
      />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t('mcp.deleteTitle', { name: deleting?.name ?? '' })}
        description={t('mcp.deleteDescription')}
        confirmLabel={t('common.delete')}
        onConfirm={() => deleting && remove.mutate(deleting)}
      />
    </>
  )
}
