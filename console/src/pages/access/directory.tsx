import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Contact, KeyRound, Pencil, Plus, Trash2, TriangleAlert, Unplug } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { ApiError, adminApi, call, etagOf } from '@/api/client'
import {
  keys,
  useDirectory,
  useDirectoryGroups,
  useProjects,
  type Directory,
  type DirectoryGroupMapping,
  type DirectoryToken,
} from '@/api/queries'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { CopyButton } from '@/components/app/copy-button'
import { EmptyState } from '@/components/app/empty-state'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { QueryState } from '@/components/app/query-state'
import { SecretOnce } from '@/components/app/secret-once'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { DialogFooter } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { describedBy } from '@/lib/field'
import { useFormat } from '@/lib/format'
import { MERGE_PATCH } from '@/lib/merge-patch'
import { useAction } from '@/lib/use-action'
import { FormDialog } from '@/pages/organizations/organization-dialogs'

import { OrgRolesEditor, ProjectRolesEditor, useRoleSummary, type OrgRoleName, type ProjectGrant } from './role-editors'

const TOKENS_MAX = 2

/** What a change of the directory may touch: itself, its groups and the roles of its people. */
const touched = (orgId: string) => [keys.directory(orgId), keys.directoryGroups(orgId), keys.members(orgId)]

async function change(orgId: string, body: { group_role_mappings: DirectoryGroupMapping[] }) {
  const path = { org_id: orgId }
  const cur = await call(adminApi.GET('/organizations/{org_id}/directory', { params: { path } }))
  return call(
    adminApi.PATCH('/organizations/{org_id}/directory', {
      params: { path, header: { 'If-Match': etagOf(cur.response) } },
      headers: MERGE_PATCH,
      body,
    }),
  )
}

/** The company directory: who sends people and groups, and what the groups give (ADR-0068). */
export function DirectoryCard({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const directory = useDirectory(orgId)
  const [connecting, setConnecting] = useState(false)
  const [disconnecting, setDisconnecting] = useState(false)
  const disconnect = useAction({
    invalidate: touched(orgId),
    success: t('access.directory.disconnected'),
    run: async () => {
      const path = { org_id: orgId }
      const cur = await call(adminApi.GET('/organizations/{org_id}/directory', { params: { path } }))
      return call(
        adminApi.DELETE('/organizations/{org_id}/directory', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
        }),
      )
    },
  })
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('access.directory.title')}</CardTitle>
        <CardDescription>{t('access.directory.description')}</CardDescription>
        {directory.isSuccess && (
          <CardAction>
            {directory.data ? (
              <Button variant="outline" size="sm" onClick={() => setDisconnecting(true)}>
                <Unplug aria-hidden />
                {t('access.directory.disconnect')}
              </Button>
            ) : (
              <Button size="sm" onClick={() => setConnecting(true)}>
                <Plus aria-hidden />
                {t('access.directory.connect')}
              </Button>
            )}
          </CardAction>
        )}
      </CardHeader>
      <CardContent>
        <QueryState query={directory}>
          {(d) =>
            d ? (
              <Connected orgId={orgId} directory={d} />
            ) : (
              <EmptyState icon={Contact} title={t('access.directory.empty')} description={t('access.directory.emptyHint')} />
            )
          }
        </QueryState>
      </CardContent>
      <FormDialog
        open={connecting}
        onOpenChange={setConnecting}
        title={t('access.directory.connect')}
        description={t('access.directory.connectDescription')}
      >
        <ConnectForm orgId={orgId} onDone={() => setConnecting(false)} />
      </FormDialog>
      <ConfirmDialog
        open={disconnecting}
        onOpenChange={setDisconnecting}
        title={t('access.directory.disconnectTitle', { name: directory.data?.display_name ?? '' })}
        description={t('access.directory.disconnectDescription')}
        confirmLabel={t('access.directory.disconnect')}
        destructive
        onConfirm={() => disconnect.mutate(undefined)}
      />
    </Card>
  )
}

function ConnectForm({ orgId, onDone }: { orgId: string; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [name, setName] = useState('')
  const mutation = useMutation({
    mutationFn: () =>
      call(
        adminApi.POST('/organizations/{org_id}/directory', {
          params: { path: { org_id: orgId } },
          body: { display_name: name.trim() },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: keys.directory(orgId) })
      toast.success(t('access.directory.connected'))
      onDone()
    },
  })
  const err = mutation.error instanceof ApiError ? mutation.error : undefined
  return (
    <form
      className="grid gap-4"
      onSubmit={(e) => {
        e.preventDefault()
        mutation.mutate()
      }}
    >
      <Field id="dir-name" label={t('access.directory.name')} error={err?.field('/display_name')}>
        <Input
          {...describedBy('dir-name', err?.field('/display_name'))}
          required
          maxLength={200}
          placeholder="Entra ID"
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
      </Field>
      <ProblemAlert error={mutation.error} />
      <Footer onCancel={onDone} busy={mutation.isPending} submit={t('access.directory.connect')} />
    </form>
  )
}

function Footer({ onCancel, busy, submit }: { onCancel: () => void; busy: boolean; submit: string }) {
  const { t } = useTranslation()
  return (
    <DialogFooter>
      <Button type="button" variant="outline" onClick={onCancel}>
        {t('common.cancel')}
      </Button>
      <Button type="submit" disabled={busy}>
        {submit}
      </Button>
    </DialogFooter>
  )
}

function Connected({ orgId, directory }: { orgId: string; directory: Directory }) {
  const { t } = useTranslation()
  return (
    <div className="grid gap-6">
      {directory.only_managed_administrators && (
        <Alert variant="warning">
          <TriangleAlert aria-hidden />
          <AlertDescription>{t('access.directory.onlyManagedAdmins')}</AlertDescription>
        </Alert>
      )}
      <dl className="grid gap-x-6 gap-y-2 text-sm sm:grid-cols-[auto_1fr]">
        <dt className="text-muted-foreground">{t('access.directory.name')}</dt>
        <dd>{directory.display_name}</dd>
        <dt className="text-muted-foreground">{t('access.directory.address')}</dt>
        <dd className="flex min-w-0 items-center gap-2">
          <code className="truncate font-mono text-xs">{directory.base_url}</code>
          <CopyButton value={directory.base_url} />
        </dd>
        <dt className="text-muted-foreground">{t('access.directory.people')}</dt>
        <dd>{t('access.directory.peopleCount', directory.people)}</dd>
      </dl>
      <Tokens orgId={orgId} tokens={directory.tokens} />
      <Mappings orgId={orgId} mappings={directory.group_role_mappings} />
    </div>
  )
}

function Tokens({ orgId, tokens }: { orgId: string; tokens: DirectoryToken[] }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const queryClient = useQueryClient()
  const [secret, setSecret] = useState<string | null>(null)
  const [revoking, setRevoking] = useState<DirectoryToken | null>(null)
  const create = useMutation({
    mutationFn: () => call(adminApi.POST('/organizations/{org_id}/directory/tokens', { params: { path: { org_id: orgId } } })),
    onSuccess: ({ data }) => {
      void queryClient.invalidateQueries({ queryKey: keys.directory(orgId) })
      setSecret(data.secret)
    },
  })
  const revoke = useAction({
    invalidate: [keys.directory(orgId)],
    success: t('access.directory.token.revoked'),
    run: (token: DirectoryToken) =>
      call(
        adminApi.DELETE('/organizations/{org_id}/directory/tokens/{directory_token_id}', {
          params: { path: { org_id: orgId, directory_token_id: token.id } },
        }),
      ),
  })
  const name = (token: DirectoryToken) => `${token.prefix}…${token.last_four}`
  return (
    <section className="grid gap-2">
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-sm font-medium">{t('access.directory.token.title')}</h3>
        {tokens.length < TOKENS_MAX && (
          <Button variant="outline" size="sm" disabled={create.isPending} onClick={() => create.mutate()}>
            <KeyRound aria-hidden />
            {t('access.directory.token.create')}
          </Button>
        )}
      </div>
      <p className="text-muted-foreground text-xs">{t('access.directory.token.hint')}</p>
      <ProblemAlert error={create.error} />
      {tokens.length > 0 && (
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t('access.directory.token.one')}</TableHead>
              <TableHead>{t('access.directory.token.lastUsed')}</TableHead>
              <TableHead className="w-10">
                <span className="sr-only">{t('common.actions')}</span>
              </TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {tokens.map((token) => (
              <TableRow key={token.id}>
                <TableCell className="font-mono text-xs">{name(token)}</TableCell>
                <TableCell className="text-muted-foreground text-sm">
                  {token.last_used_at ? fmt.relative(token.last_used_at) : t('access.directory.token.never')}
                </TableCell>
                <TableCell>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    aria-label={t('access.directory.token.revokeOf', { name: name(token) })}
                    onClick={() => setRevoking(token)}
                  >
                    <Trash2 aria-hidden />
                  </Button>
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      <FormDialog
        open={secret !== null}
        onOpenChange={(o) => !o && setSecret(null)}
        title={t('access.directory.token.created')}
        description={t('access.directory.token.createdDescription')}
      >
        {secret && <SecretOnce secret={secret} onDone={() => setSecret(null)} />}
      </FormDialog>
      <ConfirmDialog
        open={revoking !== null}
        onOpenChange={(o) => !o && setRevoking(null)}
        title={t('access.directory.token.revokeTitle', { name: revoking ? name(revoking) : '' })}
        description={t('access.directory.token.revokeDescription')}
        confirmLabel={t('access.directory.token.revoke')}
        destructive
        onConfirm={() => revoking && revoke.mutate(revoking)}
      />
    </section>
  )
}

function Mappings({ orgId, mappings }: { orgId: string; mappings: DirectoryGroupMapping[] }) {
  const { t } = useTranslation()
  const projects = useProjects(orgId)
  const groups = useDirectoryGroups(orgId)
  const summary = useRoleSummary()
  const [editing, setEditing] = useState<number | 'new' | null>(null)
  const [removing, setRemoving] = useState<DirectoryGroupMapping | null>(null)
  const names = new Map((projects.data ?? []).map((p) => [p.id, p.name]))
  const members = new Map((groups.data ?? []).map((g) => [g.display_name.toLowerCase(), g.members]))
  const unmapped = (groups.data ?? []).filter((g) => !g.mapped).map((g) => g.display_name)
  const remove = useAction({
    invalidate: touched(orgId),
    success: t('access.directory.mapping.removed'),
    run: (m: DirectoryGroupMapping) => change(orgId, { group_role_mappings: mappings.filter((x) => x.group !== m.group) }),
  })
  return (
    <section className="grid gap-2">
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-sm font-medium">{t('access.directory.mapping.title')}</h3>
        <Button variant="outline" size="sm" onClick={() => setEditing('new')}>
          <Plus aria-hidden />
          {t('access.directory.mapping.add')}
        </Button>
      </div>
      <p className="text-muted-foreground text-xs">{t('access.directory.mapping.hint')}</p>
      {mappings.length > 0 && (
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t('access.directory.mapping.group')}</TableHead>
              <TableHead>{t('access.field.roles')}</TableHead>
              <TableHead>{t('access.directory.people')}</TableHead>
              <TableHead className="w-20">
                <span className="sr-only">{t('common.actions')}</span>
              </TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {mappings.map((m, i) => (
              <TableRow key={m.group}>
                <TableCell className="font-medium">{m.group}</TableCell>
                <TableCell className="text-sm">{summary(m.roles, m.projects as ProjectGrant[], names)}</TableCell>
                <TableCell className="text-muted-foreground text-sm">
                  {groups.isSuccess ? (members.get(m.group.toLowerCase()) ?? t('access.directory.mapping.notArrived')) : '—'}
                </TableCell>
                <TableCell>
                  <div className="flex justify-end">
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t('access.directory.mapping.editOf', { name: m.group })}
                      onClick={() => setEditing(i)}
                    >
                      <Pencil aria-hidden />
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t('access.directory.mapping.removeOf', { name: m.group })}
                      onClick={() => setRemoving(m)}
                    >
                      <Trash2 aria-hidden />
                    </Button>
                  </div>
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      {unmapped.length > 0 && (
        <p className="text-muted-foreground text-xs">{t('access.directory.mapping.unmapped', { names: unmapped.join(', ') })}</p>
      )}
      <FormDialog
        open={editing !== null}
        onOpenChange={(o) => !o && setEditing(null)}
        title={t(editing === 'new' ? 'access.directory.mapping.add' : 'access.directory.mapping.edit')}
        description={t('access.directory.mapping.formDescription')}
      >
        {editing !== null && (
          <MappingForm orgId={orgId} mappings={mappings} index={editing === 'new' ? undefined : editing} known={unmapped} onDone={() => setEditing(null)} />
        )}
      </FormDialog>
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(o) => !o && setRemoving(null)}
        title={t('access.directory.mapping.removeTitle', { name: removing?.group ?? '' })}
        description={t('access.directory.mapping.removeDescription')}
        confirmLabel={t('access.directory.mapping.remove')}
        destructive
        onConfirm={() => removing && remove.mutate(removing)}
      />
    </section>
  )
}

function MappingForm({
  orgId,
  mappings,
  index,
  known,
  onDone,
}: {
  orgId: string
  mappings: DirectoryGroupMapping[]
  /** The mapping to change; a new one without. */
  index?: number
  known: string[]
  onDone: () => void
}) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const projects = useProjects(orgId)
  const before = index === undefined ? undefined : mappings[index]
  const [group, setGroup] = useState(before?.group ?? '')
  const [roles, setRoles] = useState<OrgRoleName[]>(before?.roles ?? [])
  const [grants, setGrants] = useState<ProjectGrant[]>((before?.projects ?? []) as ProjectGrant[])
  const mutation = useMutation({
    mutationFn: () => {
      const next: DirectoryGroupMapping = { group: group.trim(), roles, projects: grants }
      return change(orgId, {
        group_role_mappings: before ? mappings.map((m) => (m === before ? next : m)) : [...mappings, next],
      })
    },
    onSuccess: () => {
      touched(orgId).forEach((queryKey) => void queryClient.invalidateQueries({ queryKey }))
      toast.success(t('access.directory.mapping.saved'))
      onDone()
    },
  })
  const at = `/group_role_mappings/${index ?? mappings.length}/group`
  const err = mutation.error instanceof ApiError ? mutation.error.field(at) : undefined
  return (
    <form
      className="grid gap-5"
      onSubmit={(e: FormEvent) => {
        e.preventDefault()
        mutation.mutate()
      }}
    >
      <Field id="dm-group" label={t('access.directory.mapping.group')} error={err} hint={t('access.directory.mapping.groupHint')}>
        <Input
          {...describedBy('dm-group', err)}
          required
          maxLength={256}
          list="dm-groups"
          value={group}
          onChange={(e) => setGroup(e.target.value)}
        />
        <datalist id="dm-groups">
          {known.map((name) => (
            <option key={name} value={name} />
          ))}
        </datalist>
      </Field>
      <OrgRolesEditor idPrefix="dm-role" value={roles} onChange={setRoles} />
      <ProjectRolesEditor idPrefix="dm" projects={projects.data ?? []} value={grants} onChange={setGrants} />
      <ProblemAlert error={mutation.error} />
      <Footer onCancel={onDone} busy={mutation.isPending} submit={t('common.save')} />
    </form>
  )
}
