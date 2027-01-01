import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Plus, Trash2 } from 'lucide-react'
import { useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { ApiError, adminApi, call, etagOf, idempotencyKey } from '@/api/client'
import { keys, useProjects, type IdentityProvider, type Membership } from '@/api/queries'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { Button } from '@/components/ui/button'
import { DialogFooter } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { NativeSelect } from '@/components/ui/native-select'
import { describedBy } from '@/lib/field'
import { MERGE_PATCH } from '@/lib/merge-patch'
import { useSaveFeedback } from '@/lib/save-feedback'
import { FormDialog } from '@/pages/organizations/organization-dialogs'

import {
  OrgRolesEditor,
  PayloadReaderEditor,
  ProjectRolesEditor,
  useRoleSummary,
  type OrgRoleName,
  type ProjectGrant,
} from './role-editors'

const splitList = (s: string) =>
  s
    .split(/[\s,]+/)
    .map((x) => x.trim())
    .filter(Boolean)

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

/** Roles of a member: organization roles and one role per project. */
export function MemberDialog({
  orgId,
  member,
  open,
  onOpenChange,
}: {
  orgId: string
  member: Membership
  open: boolean
  onOpenChange: (o: boolean) => void
}) {
  const { t } = useTranslation()
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t('access.members.editTitle', { name: member.display_name })}
      description={member.email}
    >
      <MemberForm orgId={orgId} member={member} onDone={() => onOpenChange(false)} />
    </FormDialog>
  )
}

function MemberForm({ orgId, member, onDone }: { orgId: string; member: Membership; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const projects = useProjects(orgId)
  const [roles, setRoles] = useState<OrgRoleName[]>(member.roles.filter((r): r is OrgRoleName => r === 'org_admin' || r === 'auditor'))
  const [grants, setGrants] = useState<ProjectGrant[]>(member.projects as ProjectGrant[])
  const [payloadReader, setPayloadReader] = useState(member.payload_reader)
  const mutation = useMutation({
    mutationFn: async () => {
      const path = { org_id: orgId, user_id: member.user_id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/members/{user_id}', { params: { path } }))
      return call(
        adminApi.PATCH('/organizations/{org_id}/members/{user_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          headers: MERGE_PATCH,
          // The roles of who is in the directory come from its groups.
          body: member.managed ? { payload_reader: payloadReader } : { roles, projects: grants, payload_reader: payloadReader },
        }),
      )
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: keys.members(orgId) })
      void queryClient.invalidateQueries({ queryKey: ['me'] })
      toast.success(t('access.members.saved'))
      onDone()
    },
  })
  return (
    <form
      className="grid gap-5"
      onSubmit={(e) => {
        e.preventDefault()
        mutation.mutate()
      }}
    >
      {member.managed ? (
        <p className="text-muted-foreground text-sm">{t('access.members.managedHint')}</p>
      ) : (
        <OrgRolesEditor idPrefix="m-role" value={roles} onChange={setRoles} />
      )}
      <PayloadReaderEditor id="m-payload-reader" value={payloadReader} onChange={setPayloadReader} />
      {!member.managed && <ProjectRolesEditor idPrefix="m" projects={projects.data ?? []} value={grants} onChange={setGrants} />}
      <ProblemAlert error={mutation.error} />
      <Footer onCancel={onDone} busy={mutation.isPending} submit={t('common.save')} />
    </form>
  )
}

/** Invite a person by email; the invitation is accepted at their first login. */
export function InviteDialog({ orgId, open, onOpenChange }: { orgId: string; open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation()
  return (
    <FormDialog open={open} onOpenChange={onOpenChange} title={t('access.invitations.add')} description={t('access.invitations.formDescription')}>
      <InviteForm orgId={orgId} onDone={() => onOpenChange(false)} />
    </FormDialog>
  )
}

function InviteForm({ orgId, onDone }: { orgId: string; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const projects = useProjects(orgId)
  const idem = useRef(idempotencyKey())
  const [email, setEmail] = useState('')
  const [roles, setRoles] = useState<OrgRoleName[]>([])
  const [grants, setGrants] = useState<ProjectGrant[]>([])
  const [days, setDays] = useState('14')
  const mutation = useMutation({
    mutationFn: () =>
      call(
        adminApi.POST('/organizations/{org_id}/invitations', {
          params: { path: { org_id: orgId }, header: { 'Idempotency-Key': idem.current } },
          body: { email: email.trim(), roles, projects: grants, expires_in_days: Number(days) },
        }),
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: keys.invitations(orgId) })
      toast.success(t('access.invitations.created'))
      onDone()
    },
  })
  const err = mutation.error instanceof ApiError ? mutation.error : undefined
  const submit = (e: FormEvent) => {
    e.preventDefault()
    mutation.mutate()
  }
  return (
    <form className="grid gap-5" onSubmit={submit}>
      <Field id="i-email" label={t('access.field.email')} error={err?.field('/email')} hint={t('access.invitations.emailHint')}>
        <Input {...describedBy('i-email', err?.field('/email'))} type="email" required value={email} onChange={(e) => setEmail(e.target.value)} />
      </Field>
      <OrgRolesEditor idPrefix="i-role" value={roles} onChange={setRoles} />
      <ProjectRolesEditor idPrefix="i" projects={projects.data ?? []} value={grants} onChange={setGrants} />
      <Field id="i-days" label={t('access.invitations.expiresInDays')}>
        <Input
          {...describedBy('i-days')}
          type="number"
          min={1}
          max={90}
          required
          className="w-28"
          value={days}
          onChange={(e) => setDays(e.target.value)}
        />
      </Field>
      <ProblemAlert error={mutation.error} />
      <Footer onCancel={onDone} busy={mutation.isPending} submit={t('access.invitations.send')} />
    </form>
  )
}

/** Add or edit an OIDC identity provider: Google preset or any standard provider. */
export function IdentityProviderDialog({
  orgId,
  provider,
  open,
  onOpenChange,
}: {
  orgId: string
  provider?: IdentityProvider
  open: boolean
  onOpenChange: (o: boolean) => void
}) {
  const { t } = useTranslation()
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={provider ? t('access.idp.editTitle', { name: provider.display_name }) : t('access.idp.add')}
      description={t('access.idp.formDescription')}
    >
      <IdentityProviderForm orgId={orgId} provider={provider} onDone={() => onOpenChange(false)} />
    </FormDialog>
  )
}

/** A mapping as the server has it: the form edits one role, and keeps what it does not edit. */
interface MappingRow {
  claim: string
  value: string
  roles: OrgRoleName[]
  projects: ProjectGrant[]
}

function IdentityProviderForm({ orgId, provider, onDone }: { orgId: string; provider?: IdentityProvider; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const idem = useRef(idempotencyKey())
  const org = useQuery({
    queryKey: keys.organization(orgId),
    queryFn: async () => (await call(adminApi.GET('/organizations/{org_id}', { params: { path: { org_id: orgId } } }))).data,
  })
  const orgDomains = org.data?.allowed_email_domains ?? []
  const [kind, setKind] = useState<'google' | 'oidc'>(provider?.kind ?? 'google')
  const [name, setName] = useState(provider?.display_name ?? 'Google')
  const [issuer, setIssuer] = useState(provider?.issuer ?? '')
  const [clientId, setClientId] = useState(provider?.client_id ?? '')
  const [secret, setSecret] = useState('')
  const [domains, setDomains] = useState((provider?.allowed_email_domains ?? []).join(', '))
  const [scopes, setScopes] = useState((provider?.scopes ?? ['openid', 'email', 'profile']).join(' '))
  const [mappings, setMappings] = useState<MappingRow[]>(
    (provider?.group_role_mappings ?? []).map((m) => ({
      claim: m.claim ?? 'groups',
      value: m.value,
      roles: m.roles ?? [],
      projects: (m.projects ?? []) as ProjectGrant[],
    })),
  )
  const projects = useProjects(orgId)
  const projectNames = new Map((projects.data ?? []).map((p) => [p.id, p.name]))
  const summary = useRoleSummary()
  const domainList = domains.trim() ? splitList(domains.toLowerCase()) : orgDomains

  const mutation = useMutation({
    mutationFn: async () => {
      const group_role_mappings = mappings
        .filter((m) => m.claim.trim() && m.value.trim())
        .map((m) => ({ ...m, claim: m.claim.trim(), value: m.value.trim() }))
      const common = {
        display_name: name.trim(),
        client_id: clientId.trim(),
        scopes: splitList(scopes),
        allowed_email_domains: domainList,
        group_role_mappings,
      }
      if (!provider) {
        return call(
          adminApi.POST('/organizations/{org_id}/identity-providers', {
            params: { path: { org_id: orgId }, header: { 'Idempotency-Key': idem.current } },
            body: { kind, ...(kind === 'oidc' && { issuer: issuer.trim() }), client_secret: secret, ...common },
          }),
        )
      }
      const path = { org_id: orgId, idp_id: provider.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/identity-providers/{idp_id}', { params: { path } }))
      return call(
        adminApi.PATCH('/organizations/{org_id}/identity-providers/{idp_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          headers: MERGE_PATCH,
          body: { ...common, ...(secret && { client_secret: secret }) },
        }),
      )
    },
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.identityProviders(orgId) })
      saved(orgId, response, t('access.idp.saved'))
      onDone()
    },
  })
  const err = mutation.error instanceof ApiError ? mutation.error : undefined
  const submit = (e: FormEvent) => {
    e.preventDefault()
    mutation.mutate()
  }
  return (
    <form className="grid gap-4" onSubmit={submit}>
      {!provider && (
        <Field id="idp-kind" label={t('access.idp.field.kind')}>
          <NativeSelect
            id="idp-kind"
            value={kind}
            onChange={(e) => {
              const k = e.target.value as 'google' | 'oidc'
              setKind(k)
              if (k === 'oidc' && name === 'Google') setName('')
              if (k === 'google' && !name) setName('Google')
            }}
          >
            <option value="google">{t('access.idp.kind.google')}</option>
            <option value="oidc">{t('access.idp.kind.oidc')}</option>
          </NativeSelect>
        </Field>
      )}
      <Field id="idp-name" label={t('access.idp.field.name')} error={err?.field('/display_name')}>
        <Input {...describedBy('idp-name', err?.field('/display_name'))} required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
      </Field>
      {(kind === 'oidc' || provider) && (
        <Field id="idp-issuer" label={t('access.idp.field.issuer')} error={err?.field('/issuer')} hint={t('access.idp.issuerHint')}>
          <Input
            {...describedBy('idp-issuer', err?.field('/issuer'))}
            type="url"
            required
            disabled={Boolean(provider)}
            className="font-mono"
            placeholder="https://idp.example.com/realms/acme"
            value={issuer}
            onChange={(e) => setIssuer(e.target.value)}
          />
        </Field>
      )}
      <Field id="idp-client" label={t('access.idp.field.clientId')} error={err?.field('/client_id')}>
        <Input {...describedBy('idp-client', err?.field('/client_id'))} required className="font-mono" value={clientId} onChange={(e) => setClientId(e.target.value)} />
      </Field>
      <Field
        id="idp-secret"
        label={t('access.idp.field.clientSecret')}
        error={err?.field('/client_secret')}
        hint={provider ? t('access.idp.secretKeep', { last: provider.client_secret.last_four ?? '' }) : t('access.idp.secretHint')}
      >
        <Input
          {...describedBy('idp-secret', err?.field('/client_secret'))}
          type="password"
          autoComplete="off"
          required={!provider}
          value={secret}
          onChange={(e) => setSecret(e.target.value)}
        />
      </Field>
      <Field
        id="idp-domains"
        label={t('access.idp.field.domains')}
        error={err?.field('/allowed_email_domains') ?? err?.field('/allowed_email_domains/0')}
        hint={orgDomains.length ? t('access.idp.domainsHint', { domains: orgDomains.join(', ') }) : t('access.idp.noOrgDomains')}
      >
        <Input
          {...describedBy('idp-domains')}
          placeholder={orgDomains.join(', ')}
          value={domains}
          onChange={(e) => setDomains(e.target.value)}
        />
      </Field>
      <Field id="idp-scopes" label={t('access.idp.field.scopes')}>
        <Input {...describedBy('idp-scopes')} className="font-mono" value={scopes} onChange={(e) => setScopes(e.target.value)} />
      </Field>
      <fieldset className="grid gap-2">
        <legend className="mb-1 text-sm font-medium">{t('access.idp.field.mappings')}</legend>
        <p className="text-muted-foreground text-xs">{t('access.idp.mappingsHint')}</p>
        {mappings.map((m, i) => (
          <div key={i} className="grid grid-cols-[6rem_1fr_9rem_auto] items-center gap-2">
            <Input
              aria-label={t('access.idp.mapping.claim')}
              className="font-mono"
              value={m.claim}
              onChange={(e) => setMappings(mappings.map((x, j) => (j === i ? { ...x, claim: e.target.value } : x)))}
            />
            <Input
              aria-label={t('access.idp.mapping.value')}
              value={m.value}
              onChange={(e) => setMappings(mappings.map((x, j) => (j === i ? { ...x, value: e.target.value } : x)))}
            />
            <NativeSelect
              aria-label={t('access.idp.mapping.role')}
              value={m.roles.join()}
              onChange={(e) => {
                const roles = e.target.value.split(',').filter(Boolean) as OrgRoleName[]
                setMappings(mappings.map((x, j) => (j === i ? { ...x, roles } : x)))
              }}
            >
              <option value="">{t('access.role.none')}</option>
              {m.roles.length > 1 && <option value={m.roles.join()}>{summary(m.roles, [], projectNames)}</option>}
              <option value="org_admin">{t('access.role.org_admin')}</option>
              <option value="auditor">{t('access.role.auditor')}</option>
            </NativeSelect>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t('access.idp.mapping.remove')}
              onClick={() => setMappings(mappings.filter((_, j) => j !== i))}
            >
              <Trash2 aria-hidden />
            </Button>
            {m.projects.length > 0 && (
              <p className="text-muted-foreground col-span-full text-xs">{summary([], m.projects, projectNames)}</p>
            )}
          </div>
        ))}
        <div>
          <Button type="button" variant="outline" size="sm" onClick={() => setMappings([...mappings, { claim: 'groups', value: '', roles: ['auditor'], projects: [] }])}>
            <Plus aria-hidden />
            {t('access.idp.mapping.add')}
          </Button>
        </div>
      </fieldset>
      <ProblemAlert error={mutation.error} />
      <Footer onCancel={onDone} busy={mutation.isPending} submit={provider ? t('common.save') : t('common.create')} />
    </form>
  )
}
