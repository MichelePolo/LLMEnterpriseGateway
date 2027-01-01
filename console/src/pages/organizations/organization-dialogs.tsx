import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { ApiError, adminApi, call, etagOf, idempotencyKey } from '@/api/client'
import { keys, type Organization, type Project } from '@/api/queries'
import { Field } from '@/components/app/field'
import { ProblemAlert } from '@/components/app/problem-alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { describedBy } from '@/lib/field'
import { MERGE_PATCH } from '@/lib/merge-patch'
import { useSaveFeedback } from '@/lib/save-feedback'

export function FormDialog({
  open,
  onOpenChange,
  title,
  description,
  children,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  title: string
  description: string
  children: React.ReactNode
}) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t('common.close')}>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>
        {open && children}
      </DialogContent>
    </Dialog>
  )
}

/** New organization (installation administrator): the creator becomes its first admin. */
export function CreateOrganizationDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation()
  return (
    <FormDialog open={open} onOpenChange={onOpenChange} title={t('org.create.title')} description={t('org.create.description')}>
      <CreateOrganizationForm onDone={() => onOpenChange(false)} />
    </FormDialog>
  )
}

function CreateOrganizationForm({ onDone }: { onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const idem = useRef(idempotencyKey())
  const [name, setName] = useState('')
  const [slug, setSlug] = useState('')
  const [domains, setDomains] = useState('')
  const mutation = useMutation({
    mutationFn: () =>
      call(
        adminApi.POST('/organizations', {
          params: { header: { 'Idempotency-Key': idem.current } },
          body: {
            name: name.trim(),
            ...(slug.trim() && { slug: slug.trim() }),
            allowed_email_domains: domains
              .split(/[\s,]+/)
              .map((d) => d.trim().toLowerCase())
              .filter(Boolean),
          },
        }),
      ),
    onSuccess: ({ data, response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.organizations })
      // The creator is now a member: /me lists the new organization.
      void queryClient.invalidateQueries({ queryKey: ['me'] })
      saved(data.id, response, t('org.create.done'))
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
      <Field id="o-name" label={t('org.field.name')} error={err?.field('/name')}>
        <Input {...describedBy('o-name', err?.field('/name'))} required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
      </Field>
      <Field id="o-slug" label={t('org.field.slug')} optional={t('common.optional')} error={err?.field('/slug')} hint={t('org.create.slugHint')}>
        <Input
          {...describedBy('o-slug', err?.field('/slug'))}
          pattern="[a-z0-9][a-z0-9\-]{0,62}"
          className="font-mono"
          value={slug}
          onChange={(e) => setSlug(e.target.value)}
        />
      </Field>
      <Field id="o-domains" label={t('org.field.domains')} optional={t('common.optional')} hint={t('org.create.domainsHint')}>
        <Input {...describedBy('o-domains')} value={domains} placeholder="example.com" onChange={(e) => setDomains(e.target.value)} />
      </Field>
      <ProblemAlert error={mutation.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending}>
          {t('common.create')}
        </Button>
      </DialogFooter>
    </form>
  )
}

/** Name and settings of an organization (organization administrator). */
export function EditOrganizationDialog({
  organization,
  open,
  onOpenChange,
}: {
  organization: Organization
  open: boolean
  onOpenChange: (o: boolean) => void
}) {
  const { t } = useTranslation()
  return (
    <FormDialog open={open} onOpenChange={onOpenChange} title={t('org.edit.title')} description={t('org.edit.description')}>
      <EditOrganizationForm organization={organization} onDone={() => onOpenChange(false)} />
    </FormDialog>
  )
}

function EditOrganizationForm({ organization, onDone }: { organization: Organization; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const [name, setName] = useState(organization.name)
  const [membersKeys, setMembersKeys] = useState(organization.settings.members_can_create_keys ?? true)
  const [disclose, setDisclose] = useState(organization.settings.disclose_deployment_header ?? false)
  const [chat, setChat] = useState(organization.settings.chat_enabled ?? true)
  const [currency, setCurrency] = useState(organization.settings.currency ?? 'USD')
  const mutation = useMutation({
    mutationFn: async () => {
      const path = { org_id: organization.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}', { params: { path } }))
      return call(
        adminApi.PATCH('/organizations/{org_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          headers: MERGE_PATCH,
          body: {
            name: name.trim(),
            settings: {
              members_can_create_keys: membersKeys,
              disclose_deployment_header: disclose,
              chat_enabled: chat,
              currency: currency.trim().toUpperCase(),
            },
          },
        }),
      )
    },
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.organizations })
      void queryClient.invalidateQueries({ queryKey: keys.organization(organization.id) })
      void queryClient.invalidateQueries({ queryKey: ['me'] })
      saved(organization.id, response)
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
      <Field id="oe-name" label={t('org.field.name')} error={err?.field('/name')}>
        <Input {...describedBy('oe-name', err?.field('/name'))} required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
      </Field>
      <Field id="oe-currency" label={t('org.field.currency')} hint={t('org.edit.currencyHint')} error={err?.field('/settings/currency')}>
        <Input
          {...describedBy('oe-currency', err?.field('/settings/currency'))}
          required
          className="w-28 font-mono uppercase"
          maxLength={3}
          pattern="[A-Za-z]{3}"
          value={currency}
          onChange={(e) => setCurrency(e.target.value)}
        />
      </Field>
      <div className="flex items-start gap-2">
        <Switch id="oe-keys" checked={membersKeys} onCheckedChange={setMembersKeys} />
        <div className="grid gap-1">
          <Label htmlFor="oe-keys">{t('org.field.membersCanCreateKeys')}</Label>
          <p className="text-muted-foreground text-xs">{t('org.edit.membersKeysHint')}</p>
        </div>
      </div>
      <div className="flex items-start gap-2">
        <Switch id="oe-disclose" checked={disclose} onCheckedChange={setDisclose} />
        <div className="grid gap-1">
          <Label htmlFor="oe-disclose">{t('org.field.discloseDeployment')}</Label>
          <p className="text-muted-foreground text-xs">{t('org.edit.discloseHint')}</p>
        </div>
      </div>
      <div className="flex items-start gap-2">
        <Switch id="oe-chat" checked={chat} onCheckedChange={setChat} />
        <div className="grid gap-1">
          <Label htmlFor="oe-chat">{t('org.field.chatEnabled')}</Label>
          <p className="text-muted-foreground text-xs">{t('org.edit.chatHint')}</p>
        </div>
      </div>
      <ProblemAlert error={mutation.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending}>
          {t('common.save')}
        </Button>
      </DialogFooter>
    </form>
  )
}

/** Create or edit a project. */
export function ProjectDialog({
  orgId,
  project,
  open,
  onOpenChange,
}: {
  orgId: string
  project?: Project
  open: boolean
  onOpenChange: (o: boolean) => void
}) {
  const { t } = useTranslation()
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={project ? t('projects.form.editTitle') : t('projects.form.createTitle')}
      description={t('projects.form.description')}
    >
      <ProjectForm orgId={orgId} project={project} onDone={() => onOpenChange(false)} />
    </FormDialog>
  )
}

function ProjectForm({ orgId, project, onDone }: { orgId: string; project?: Project; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const idem = useRef(idempotencyKey())
  const [name, setName] = useState(project?.name ?? '')
  const [slug, setSlug] = useState('')
  const [description, setDescription] = useState(project?.description ?? '')
  const mutation = useMutation({
    mutationFn: async () => {
      if (!project) {
        return call(
          adminApi.POST('/organizations/{org_id}/projects', {
            params: { path: { org_id: orgId }, header: { 'Idempotency-Key': idem.current } },
            body: { name: name.trim(), ...(slug.trim() && { slug: slug.trim() }), description: description.trim() },
          }),
        )
      }
      const path = { org_id: orgId, project_id: project.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/projects/{project_id}', { params: { path } }))
      return call(
        adminApi.PATCH('/organizations/{org_id}/projects/{project_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          headers: MERGE_PATCH,
          body: { name: name.trim(), description: description.trim() },
        }),
      )
    },
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.projects(orgId) })
      void queryClient.invalidateQueries({ queryKey: ['me'] })
      saved(orgId, response)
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
      <Field id="pr-name" label={t('projects.field.name')} error={err?.field('/name')}>
        <Input {...describedBy('pr-name', err?.field('/name'))} required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
      </Field>
      {!project && (
        <Field id="pr-slug" label={t('projects.field.slug')} optional={t('common.optional')} error={err?.field('/slug')} hint={t('org.create.slugHint')}>
          <Input
            {...describedBy('pr-slug', err?.field('/slug'))}
            pattern="[a-z0-9][a-z0-9\-]{0,62}"
            className="font-mono"
            value={slug}
            onChange={(e) => setSlug(e.target.value)}
          />
        </Field>
      )}
      <Field id="pr-description" label={t('projects.field.description')} optional={t('common.optional')}>
        <Textarea {...describedBy('pr-description')} value={description} onChange={(e) => setDescription(e.target.value)} />
      </Field>
      <ProblemAlert error={mutation.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending}>
          {project ? t('common.save') : t('common.create')}
        </Button>
      </DialogFooter>
    </form>
  )
}

/** Email domains of an organization (installation administrator only). */
export function EmailDomainsDialog({
  organization,
  open,
  onOpenChange,
}: {
  organization: Organization
  open: boolean
  onOpenChange: (o: boolean) => void
}) {
  const { t } = useTranslation()
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t('org.domains.title', { name: organization.name })}
      description={t('org.domains.description')}
    >
      <EmailDomainsForm organization={organization} onDone={() => onOpenChange(false)} />
    </FormDialog>
  )
}

function EmailDomainsForm({ organization, onDone }: { organization: Organization; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const [domains, setDomains] = useState((organization.allowed_email_domains ?? []).join(', '))
  const mutation = useMutation({
    mutationFn: async () => {
      const path = { org_id: organization.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}', { params: { path } }))
      return call(
        adminApi.PUT('/organizations/{org_id}/email-domains', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          body: {
            allowed_email_domains: domains
              .split(/[\s,]+/)
              .map((d) => d.trim().toLowerCase())
              .filter(Boolean),
          },
        }),
      )
    },
    onSuccess: ({ response }) => {
      void queryClient.invalidateQueries({ queryKey: keys.organizations })
      void queryClient.invalidateQueries({ queryKey: keys.organization(organization.id) })
      saved(organization.id, response, t('org.domains.saved'))
      onDone()
    },
  })
  return (
    <form
      className="grid gap-4"
      onSubmit={(e) => {
        e.preventDefault()
        mutation.mutate()
      }}
    >
      <Field id="od-domains" label={t('org.field.domains')} hint={t('org.domains.hint')}>
        <Input {...describedBy('od-domains')} value={domains} placeholder="example.com, gmail.com" onChange={(e) => setDomains(e.target.value)} />
      </Field>
      <ProblemAlert error={mutation.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending}>
          {t('common.save')}
        </Button>
      </DialogFooter>
    </form>
  )
}

/** Gives an organization an administrator, by email (installation administrator only). */
export function NominateAdminDialog({
  organization,
  open,
  onOpenChange,
}: {
  organization: Organization
  open: boolean
  onOpenChange: (o: boolean) => void
}) {
  const { t } = useTranslation()
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t('org.nominate.title', { name: organization.name })}
      description={t('org.nominate.description')}
    >
      <NominateAdminForm organization={organization} onDone={() => onOpenChange(false)} />
    </FormDialog>
  )
}

function NominateAdminForm({ organization, onDone }: { organization: Organization; onDone: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [email, setEmail] = useState('')
  const mutation = useMutation({
    mutationFn: () =>
      call(
        adminApi.POST('/organizations/{org_id}/administrators', {
          params: { path: { org_id: organization.id } },
          body: { email: email.trim() },
        }),
      ),
    onSuccess: ({ data }) => {
      void queryClient.invalidateQueries({ queryKey: keys.members(organization.id) })
      void queryClient.invalidateQueries({ queryKey: keys.invitations(organization.id) })
      toast.success(t(`org.nominate.${data.outcome}`, { email: data.email }))
      onDone()
    },
  })
  const err = mutation.error instanceof ApiError ? mutation.error.field('/email') : undefined
  const domains = (organization.allowed_email_domains ?? []).join(', ')
  return (
    <form
      className="grid gap-4"
      onSubmit={(e) => {
        e.preventDefault()
        mutation.mutate()
      }}
    >
      <Field
        id="na-email"
        label={t('access.field.email')}
        error={err}
        hint={domains ? t('org.nominate.hint', { domains }) : t('org.nominate.noDomains')}
      >
        <Input {...describedBy('na-email', err)} type="email" required value={email} onChange={(e) => setEmail(e.target.value)} />
      </Field>
      <ProblemAlert error={mutation.error} />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" disabled={mutation.isPending || !domains}>
          {t('org.nominate.submit')}
        </Button>
      </DialogFooter>
    </form>
  )
}
