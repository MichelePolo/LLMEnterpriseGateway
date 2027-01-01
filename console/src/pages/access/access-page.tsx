import { Fingerprint, LogOut, MailPlus, MoreHorizontal, Pencil, Plus, ShieldOff, Trash2, UserCheck, UserMinus, Users, UserX, X } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { adminApi, call, etagOf } from '@/api/client'
import {
  keys,
  useIdentityProviders,
  useInvitations,
  useMembers,
  useProjects,
  useSessions,
  type ConsoleSession,
  type IdentityProvider,
  type Invitation,
  type Membership,
} from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { useMe } from '@/auth/session'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { CopyButton } from '@/components/app/copy-button'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { SessionsTable } from '@/components/app/sessions-table'
import { StatusBadge, type StatusTone } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useFormat } from '@/lib/format'
import { MERGE_PATCH } from '@/lib/merge-patch'
import { useAction } from '@/lib/use-action'
import { NoOrganization } from '@/pages/no-organization'

import { IdentityProviderDialog, InviteDialog, MemberDialog } from './access-dialogs'
import { DirectoryCard } from './directory'
import { useRoleSummary, type ProjectGrant } from './role-editors'

/** People, invitations and identity providers of the organization (6.3). */
export function AccessPage() {
  const { t } = useTranslation()
  const { current, isOrgAdmin } = useOrganization()
  if (!current) return <NoOrganization />
  return (
    <>
      <PageHeader title={t('nav.access')} description={t('access.description')} />
      {isOrgAdmin ? (
        <>
          <IdentityProvidersCard orgId={current.organization_id} />
          <DirectoryCard orgId={current.organization_id} />
          <MembersCard orgId={current.organization_id} />
          <InvitationsCard orgId={current.organization_id} />
          <SessionsCard orgId={current.organization_id} />
        </>
      ) : (
        <EmptyState icon={ShieldOff} title={t('access.forbidden')} />
      )}
    </>
  )
}

function useProjectNames(orgId: string) {
  const projects = useProjects(orgId)
  return { projects: projects.data ?? [], names: new Map((projects.data ?? []).map((p) => [p.id, p.name])) }
}

function MembersCard({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const me = useMe()
  const members = useMembers(orgId)
  const { names } = useProjectNames(orgId)
  const summary = useRoleSummary()
  const [editing, setEditing] = useState<Membership | null>(null)
  const [removing, setRemoving] = useState<Membership | null>(null)
  const [switching, setSwitching] = useState<Membership | null>(null)
  const [closing, setClosing] = useState<Membership | null>(null)

  const setActive = async (m: Membership, active: boolean) => {
    const path = { org_id: orgId, user_id: m.user_id }
    const cur = await call(adminApi.GET('/organizations/{org_id}/members/{user_id}', { params: { path } }))
    return call(
      adminApi.PATCH('/organizations/{org_id}/members/{user_id}', {
        params: { path, header: { 'If-Match': etagOf(cur.response) } },
        headers: MERGE_PATCH,
        body: { active },
      }),
    )
  }
  const touched = [keys.members(orgId), keys.sessions(orgId), ['org', orgId, 'keys']]
  const deactivate = useAction({
    invalidate: touched,
    success: t('access.members.deactivated'),
    run: (m: Membership) => setActive(m, false),
  })
  const reactivate = useAction({
    invalidate: touched,
    success: t('access.members.reactivated'),
    run: (m: Membership) => setActive(m, true),
  })
  const closeSessions = useAction({
    invalidate: [keys.sessions(orgId)],
    success: t('sessions.closedOf'),
    run: (m: Membership) =>
      call(
        adminApi.DELETE('/organizations/{org_id}/members/{user_id}/sessions', {
          params: { path: { org_id: orgId, user_id: m.user_id } },
        }),
      ),
  })
  const keyCount = (m: Membership) => m.active_keys.reduce((n, k) => n + k.count, 0)
  const keyProjects = (m: Membership) => m.active_keys.map((k) => `${names.get(k.project_id) ?? k.project_id} (${k.count})`).join(', ')

  const remove = useAction({
    invalidate: [keys.members(orgId)],
    success: t('access.members.removed'),
    run: async (m: Membership) => {
      const path = { org_id: orgId, user_id: m.user_id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/members/{user_id}', { params: { path } }))
      return call(
        adminApi.DELETE('/organizations/{org_id}/members/{user_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
        }),
      )
    },
  })

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('access.members.title')}</CardTitle>
        <CardDescription>{t('access.members.description')}</CardDescription>
      </CardHeader>
      <CardContent>
        <QueryState query={members}>
          {(list) => (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t('access.field.person')}</TableHead>
                  <TableHead>{t('access.field.roles')}</TableHead>
                  <TableHead>{t('access.field.lastLogin')}</TableHead>
                  <TableHead className="w-10">
                    <span className="sr-only">{t('common.actions')}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((m) => (
                  <TableRow key={m.user_id}>
                    <TableCell>
                      <div className="font-medium">
                        {m.display_name}
                        {m.user_id === me.id && (
                          <StatusBadge tone="info" className="ml-2">
                            {t('access.members.you')}
                          </StatusBadge>
                        )}
                        {m.managed && (
                          <StatusBadge tone="info" className="ml-2">
                            {t('access.members.managed')}
                          </StatusBadge>
                        )}
                        {!m.active && (
                          <StatusBadge tone="neutral" className="ml-2">
                            <span title={fmt.dateTime(m.deactivated_at)}>{t('access.members.inactive')}</span>
                          </StatusBadge>
                        )}
                      </div>
                      <div className="text-muted-foreground text-xs">{m.email}</div>
                    </TableCell>
                    <TableCell className="text-sm">
                      {summary(m.roles, m.projects as ProjectGrant[], names)}
                      {m.payload_reader && (
                        <StatusBadge tone="warning" className="ml-2">
                          {t('access.payloadReader.label')}
                        </StatusBadge>
                      )}
                      {!m.active && keyCount(m) > 0 && (
                        <StatusBadge tone="warning" className="ml-2">
                          <span title={keyProjects(m)}>{t('access.members.keysLeft', { count: keyCount(m) })}</span>
                        </StatusBadge>
                      )}
                    </TableCell>
                    <TableCell className="text-muted-foreground text-sm">{fmt.relative(m.last_login_at)}</TableCell>
                    <TableCell>
                      {/* Who left the directory comes back only from there. */}
                      {(m.active || !m.managed) && (
                        <DropdownMenu>
                          <DropdownMenuTrigger asChild>
                            <Button variant="ghost" size="icon-sm" aria-label={t('common.actionsFor', { name: m.display_name })}>
                              <MoreHorizontal aria-hidden />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent align="end">
                            {m.active && (
                              <DropdownMenuItem onSelect={() => setEditing(m)}>
                                <Pencil aria-hidden />
                                {t(m.managed ? 'access.members.editPermissions' : 'access.members.editRoles')}
                              </DropdownMenuItem>
                            )}
                            {m.active && m.user_id !== me.id && (
                              <DropdownMenuItem onSelect={() => setClosing(m)}>
                                <LogOut aria-hidden />
                                {t('sessions.closeAllOf')}
                              </DropdownMenuItem>
                            )}
                            {m.user_id !== me.id && (
                              <DropdownMenuItem onSelect={() => setSwitching(m)}>
                                {m.active ? <UserX aria-hidden /> : <UserCheck aria-hidden />}
                                {t(m.active ? 'access.members.deactivate' : 'access.members.reactivate')}
                              </DropdownMenuItem>
                            )}
                            {!m.managed && (
                              <DropdownMenuItem variant="destructive" onSelect={() => setRemoving(m)}>
                                <UserMinus aria-hidden />
                                {t('access.members.remove')}
                              </DropdownMenuItem>
                            )}
                          </DropdownMenuContent>
                        </DropdownMenu>
                      )}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </QueryState>
      </CardContent>
      {editing && <MemberDialog orgId={orgId} member={editing} open onOpenChange={(o) => !o && setEditing(null)} />}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(o) => !o && setRemoving(null)}
        title={t('access.members.removeTitle', { name: removing?.display_name ?? '' })}
        description={t('access.members.removeDescription')}
        confirmLabel={t('access.members.remove')}
        destructive
        onConfirm={() => removing && remove.mutate(removing)}
      />
      <ConfirmDialog
        open={switching !== null}
        onOpenChange={(o) => !o && setSwitching(null)}
        title={t(switching?.active ? 'access.members.deactivateTitle' : 'access.members.reactivateTitle', { name: switching?.display_name ?? '' })}
        description={
          switching && (
            <>
              {t(switching.active ? 'access.members.deactivateDescription' : 'access.members.reactivateDescription')}
              {switching.managed && <span className="mt-2 block font-medium">{t('access.members.deactivateManaged')}</span>}
              {switching.active && keyCount(switching) > 0 && (
                <span className="mt-2 block font-medium">
                  {t('access.members.deactivateKeys', { count: keyCount(switching), projects: keyProjects(switching) })}
                </span>
              )}
            </>
          )
        }
        confirmLabel={t(switching?.active ? 'access.members.deactivate' : 'access.members.reactivate')}
        destructive={switching?.active ?? false}
        onConfirm={() => switching && (switching.active ? deactivate : reactivate).mutate(switching)}
      />
      <ConfirmDialog
        open={closing !== null}
        onOpenChange={(o) => !o && setClosing(null)}
        title={t('sessions.closeAllOfTitle', { name: closing?.display_name ?? '' })}
        description={t('sessions.closeAllOfDescription')}
        confirmLabel={t('sessions.closeAllOf')}
        onConfirm={() => closing && closeSessions.mutate(closing)}
      />
    </Card>
  )
}

/** Who has the console open now, and the way to close it (ADR-0068). */
function SessionsCard({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const sessions = useSessions(orgId)
  const close = useAction({
    invalidate: [keys.sessions(orgId)],
    success: t('sessions.closed'),
    run: (s: ConsoleSession) =>
      call(
        adminApi.DELETE('/organizations/{org_id}/sessions/{session_id}', {
          params: { path: { org_id: orgId, session_id: s.id } },
        }),
      ),
  })
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('sessions.title')}</CardTitle>
        <CardDescription>{t('sessions.orgDescription')}</CardDescription>
      </CardHeader>
      <CardContent>
        <QueryState query={sessions}>
          {(list) =>
            list.length === 0 ? (
              <EmptyState icon={Users} title={t('sessions.empty')} />
            ) : (
              <SessionsTable sessions={list} people onClose={(s) => close.mutate(s)} />
            )
          }
        </QueryState>
      </CardContent>
    </Card>
  )
}

const INVITATION_TONE: Record<Invitation['status'], StatusTone> = {
  pending: 'info',
  accepted: 'success',
  expired: 'neutral',
  cancelled: 'neutral',
}

function InvitationsCard({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const invitations = useInvitations(orgId)
  const { names } = useProjectNames(orgId)
  const summary = useRoleSummary()
  const [inviting, setInviting] = useState(false)
  const [cancelling, setCancelling] = useState<Invitation | null>(null)

  const cancel = useAction({
    invalidate: [keys.invitations(orgId)],
    success: t('access.invitations.cancelled'),
    run: (i: Invitation) =>
      call(
        adminApi.DELETE('/organizations/{org_id}/invitations/{invitation_id}', {
          params: { path: { org_id: orgId, invitation_id: i.id } },
        }),
      ),
  })

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('access.invitations.title')}</CardTitle>
        <CardDescription>{t('access.invitations.description')}</CardDescription>
        <CardAction>
          <Button size="sm" onClick={() => setInviting(true)}>
            <MailPlus aria-hidden />
            {t('access.invitations.add')}
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent>
        <QueryState query={invitations}>
          {(list) =>
            list.length === 0 ? (
              <EmptyState icon={Users} title={t('access.invitations.empty')} />
            ) : (
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>{t('access.field.email')}</TableHead>
                    <TableHead>{t('access.field.roles')}</TableHead>
                    <TableHead>{t('access.field.status')}</TableHead>
                    <TableHead>{t('access.field.expires')}</TableHead>
                    <TableHead className="w-10">
                      <span className="sr-only">{t('common.actions')}</span>
                    </TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {[...list].reverse().map((i) => (
                    <TableRow key={i.id}>
                      <TableCell className="font-medium">{i.email}</TableCell>
                      <TableCell className="text-sm">{summary(i.roles, i.projects as ProjectGrant[], names)}</TableCell>
                      <TableCell>
                        <StatusBadge tone={INVITATION_TONE[i.status]}>{t(`access.invitations.status.${i.status}`)}</StatusBadge>
                      </TableCell>
                      <TableCell className="text-muted-foreground text-sm">{fmt.date(i.expires_at)}</TableCell>
                      <TableCell>
                        {i.status === 'pending' && (
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            aria-label={t('access.invitations.cancelFor', { email: i.email })}
                            onClick={() => setCancelling(i)}
                          >
                            <X aria-hidden />
                          </Button>
                        )}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            )
          }
        </QueryState>
      </CardContent>
      <InviteDialog orgId={orgId} open={inviting} onOpenChange={setInviting} />
      <ConfirmDialog
        open={cancelling !== null}
        onOpenChange={(o) => !o && setCancelling(null)}
        title={t('access.invitations.cancelTitle', { email: cancelling?.email ?? '' })}
        description={t('access.invitations.cancelDescription')}
        confirmLabel={t('access.invitations.cancel')}
        destructive
        onConfirm={() => cancelling && cancel.mutate(cancelling)}
      />
    </Card>
  )
}

function IdentityProvidersCard({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const idps = useIdentityProviders(orgId)
  const [formOpen, setFormOpen] = useState(false)
  const [editing, setEditing] = useState<IdentityProvider | undefined>()
  const [deleting, setDeleting] = useState<IdentityProvider | null>(null)
  const [toggling, setToggling] = useState<IdentityProvider | null>(null)
  // The console is served from the public URL, so this is the callback to register.
  const callback = idps.data?.[0]?.redirect_uri ?? `${globalThis.location.origin}/admin/v1/auth/callback`

  const path = (i: IdentityProvider) => ({ org_id: orgId, idp_id: i.id })
  const current = async (i: IdentityProvider) =>
    call(adminApi.GET('/organizations/{org_id}/identity-providers/{idp_id}', { params: { path: path(i) } }))
  const toggle = useAction({
    orgId,
    invalidate: [keys.identityProviders(orgId)],
    success: t('access.idp.saved'),
    run: async (i: IdentityProvider) =>
      call(
        adminApi.PATCH('/organizations/{org_id}/identity-providers/{idp_id}', {
          params: { path: path(i), header: { 'If-Match': etagOf((await current(i)).response) } },
          headers: MERGE_PATCH,
          body: { enabled: !i.enabled },
        }),
      ),
  })
  const remove = useAction({
    orgId,
    invalidate: [keys.identityProviders(orgId)],
    success: t('access.idp.deleted'),
    run: async (i: IdentityProvider) =>
      call(
        adminApi.DELETE('/organizations/{org_id}/identity-providers/{idp_id}', {
          params: { path: path(i), header: { 'If-Match': etagOf((await current(i)).response) } },
        }),
      ),
  })

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('access.idp.title')}</CardTitle>
        <CardDescription>{t('access.idp.description')}</CardDescription>
        <CardAction>
          <Button
            size="sm"
            onClick={() => {
              setEditing(undefined)
              setFormOpen(true)
            }}
          >
            <Plus aria-hidden />
            {t('access.idp.add')}
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent className="grid gap-4">
        <div className="grid gap-1.5">
          <p className="text-sm font-medium">{t('access.idp.callback')}</p>
          <div className="flex items-center gap-2">
            <code className="bg-muted min-w-0 flex-1 truncate rounded-md px-2 py-1.5 font-mono text-xs">{callback}</code>
            <CopyButton value={callback} />
          </div>
          <p className="text-muted-foreground text-xs">{t('access.idp.callbackHint')}</p>
        </div>
        <QueryState query={idps}>
          {(list) =>
            list.length === 0 ? (
              <EmptyState icon={Fingerprint} title={t('access.idp.empty')} description={t('access.idp.emptyHint')} />
            ) : (
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>{t('access.idp.field.name')}</TableHead>
                    <TableHead>{t('access.idp.field.issuer')}</TableHead>
                    <TableHead>{t('access.idp.field.domains')}</TableHead>
                    <TableHead>{t('access.idp.field.enabled')}</TableHead>
                    <TableHead className="w-10">
                      <span className="sr-only">{t('common.actions')}</span>
                    </TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {list.map((i) => (
                    <TableRow key={i.id}>
                      <TableCell>
                        <div className="font-medium">{i.display_name}</div>
                        <div className="text-muted-foreground text-xs">{t(`access.idp.kind.${i.kind}`)}</div>
                      </TableCell>
                      <TableCell className="max-w-64 truncate font-mono text-xs">{i.issuer}</TableCell>
                      <TableCell className="text-sm">{i.allowed_email_domains?.join(', ')}</TableCell>
                      <TableCell>
                        <Switch
                          checked={i.enabled}
                          aria-label={t('access.idp.toggle', { name: i.display_name })}
                          onCheckedChange={() => setToggling(i)}
                        />
                      </TableCell>
                      <TableCell>
                        <DropdownMenu>
                          <DropdownMenuTrigger asChild>
                            <Button variant="ghost" size="icon-sm" aria-label={t('common.actionsFor', { name: i.display_name })}>
                              <MoreHorizontal aria-hidden />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent align="end">
                            <DropdownMenuItem
                              onSelect={() => {
                                setEditing(i)
                                setFormOpen(true)
                              }}
                            >
                              <Pencil aria-hidden />
                              {t('common.edit')}
                            </DropdownMenuItem>
                            <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(i)}>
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
      </CardContent>
      <IdentityProviderDialog orgId={orgId} provider={editing} open={formOpen} onOpenChange={setFormOpen} />
      <ConfirmDialog
        open={toggling !== null}
        onOpenChange={(o) => !o && setToggling(null)}
        title={t(toggling?.enabled ? 'access.idp.disableTitle' : 'access.idp.enableTitle', { name: toggling?.display_name ?? '' })}
        description={t(toggling?.enabled ? 'access.idp.disableDescription' : 'access.idp.enableDescription')}
        confirmLabel={t(toggling?.enabled ? 'access.idp.disable' : 'access.idp.enable')}
        destructive={toggling?.enabled}
        onConfirm={() => toggling && toggle.mutate(toggling)}
      />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t('access.idp.deleteTitle', { name: deleting?.display_name ?? '' })}
        description={t('access.idp.deleteDescription')}
        confirmLabel={t('common.delete')}
        destructive
        onConfirm={() => deleting && remove.mutate(deleting)}
      />
    </Card>
  )
}
