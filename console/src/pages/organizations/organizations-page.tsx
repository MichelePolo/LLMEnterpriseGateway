import { useQuery } from '@tanstack/react-query'
import { Archive, Building2, FileText, FolderKanban, Gauge, MoreHorizontal, Pencil, Plus, ShieldCheck, UserCog } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { adminApi, call, etagOf } from '@/api/client'
import { keys, useOrganizations, useProjects, type Organization, type Project } from '@/api/queries'
import { useOrganization } from '@/auth/organization'
import { useMe } from '@/auth/session'
import { ConfirmDialog } from '@/components/app/confirm-dialog'
import { EmptyState } from '@/components/app/empty-state'
import { PageHeader } from '@/components/app/page-header'
import { QueryState } from '@/components/app/query-state'
import { StatusBadge } from '@/components/app/status-badge'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { MERGE_PATCH } from '@/lib/merge-patch'
import { useAction } from '@/lib/use-action'

import { LimitsDialog, limitsSummary, useLimits, type LimitTarget } from '@/pages/limits/limits'
import { GuardrailsDialog, useGuardrails } from '@/pages/limits/guardrails'
import { LoggingPolicyDialog, loggingPolicySummary, useLoggingPolicy } from '@/pages/limits/logging'

import { CreateOrganizationDialog, EditOrganizationDialog, EmailDomainsDialog, NominateAdminDialog, ProjectDialog } from './organization-dialogs'

export function OrganizationsPage() {
  const { t } = useTranslation()
  const me = useMe()
  const { current } = useOrganization()
  return (
    <>
      <PageHeader title={t('nav.organizations')} description={t('org.description')} />
      {current ? (
        <CurrentOrganization orgId={current.organization_id} />
      ) : (
        <EmptyState icon={Building2} title={t('org.none.title')} description={t('org.none.description')} />
      )}
      {me.installation_admin && <AllOrganizations />}
    </>
  )
}

function CurrentOrganization({ orgId }: { orgId: string }) {
  const { t } = useTranslation()
  const { isOrgAdmin } = useOrganization()
  const org = useQuery({
    queryKey: keys.organization(orgId),
    queryFn: async () => (await call(adminApi.GET('/organizations/{org_id}', { params: { path: { org_id: orgId } } }))).data,
  })
  const projects = useProjects(orgId)
  const [editOrg, setEditOrg] = useState(false)
  const [editing, setEditing] = useState<Project | undefined>()
  const [projectOpen, setProjectOpen] = useState(false)
  const [archiving, setArchiving] = useState<Project | null>(null)
  const [limitsOf, setLimitsOf] = useState<LimitTarget | null>(null)
  const orgLimits = useLimits({ level: 'organization', orgId, name: '' })
  const [loggingOf, setLoggingOf] = useState<LimitTarget | null>(null)
  const orgLogging = useLoggingPolicy({ level: 'organization', orgId, name: '' })
  const [guardrailsOf, setGuardrailsOf] = useState<LimitTarget | null>(null)
  const orgGuardrails = useGuardrails({ level: 'organization', orgId, name: '' })

  const archive = useAction({
    orgId,
    invalidate: [keys.projects(orgId), ['me']],
    success: t('projects.archived'),
    run: async (p: Project) => {
      const path = { org_id: orgId, project_id: p.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}/projects/{project_id}', { params: { path } }))
      return call(
        adminApi.DELETE('/organizations/{org_id}/projects/{project_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
        }),
      )
    },
  })

  return (
    <>
      <QueryState query={org} rows={2}>
        {(o) => (
          <Card>
            <CardHeader>
              <CardTitle>{o.name}</CardTitle>
              <CardDescription className="font-mono text-xs">{o.slug}</CardDescription>
              {isOrgAdmin && (
                <CardAction>
                  <Button variant="outline" size="sm" onClick={() => setEditOrg(true)}>
                    <Pencil aria-hidden />
                    {t('common.edit')}
                  </Button>
                </CardAction>
              )}
            </CardHeader>
            <CardContent>
              <dl className="grid gap-x-6 gap-y-2 text-sm sm:grid-cols-[auto_1fr]">
                <dt className="text-muted-foreground">{t('org.field.status')}</dt>
                <dd>
                  <StatusBadge tone={o.status === 'active' ? 'success' : 'destructive'}>{t(`org.status.${o.status}`)}</StatusBadge>
                </dd>
                <dt className="text-muted-foreground">{t('org.field.membersCanCreateKeys')}</dt>
                <dd>{o.settings.members_can_create_keys === false ? t('common.no') : t('common.yes')}</dd>
                <dt className="text-muted-foreground">{t('org.field.discloseDeployment')}</dt>
                <dd>{o.settings.disclose_deployment_header ? t('common.yes') : t('common.no')}</dd>
                <dt className="text-muted-foreground">{t('org.field.chatEnabled')}</dt>
                <dd>{o.settings.chat_enabled === false ? t('common.no') : t('common.yes')}</dd>
                <dt className="text-muted-foreground">{t('org.field.domains')}</dt>
                <dd>{o.allowed_email_domains?.length ? o.allowed_email_domains.join(', ') : '—'}</dd>
                <dt className="text-muted-foreground">{t('limits.title')}</dt>
                <dd className="flex flex-wrap items-center gap-2">
                  <span>{limitsSummary(t, orgLimits.data).join(' · ') || t('limits.none')}</span>
                  {isOrgAdmin && (
                    <Button variant="ghost" size="sm" onClick={() => setLimitsOf({ level: 'organization', orgId, name: o.name })}>
                      <Gauge aria-hidden />
                      {t('limits.edit')}
                    </Button>
                  )}
                </dd>
                <dt className="text-muted-foreground">{t('logging.title')}</dt>
                <dd className="flex flex-wrap items-center gap-2">
                  <span>{loggingPolicySummary(t, orgLogging.data) || t('logging.defaults')}</span>
                  {isOrgAdmin && (
                    <Button variant="ghost" size="sm" onClick={() => setLoggingOf({ level: 'organization', orgId, name: o.name })}>
                      <FileText aria-hidden />
                      {t('logging.edit')}
                    </Button>
                  )}
                </dd>
                <dt className="text-muted-foreground">{t('guardrails.title')}</dt>
                <dd className="flex flex-wrap items-center gap-2">
                  <span>{orgGuardrails.data?.rules.map((r) => r.name).join(', ') || t('guardrails.none')}</span>
                  {isOrgAdmin && (
                    <Button variant="ghost" size="sm" onClick={() => setGuardrailsOf({ level: 'organization', orgId, name: o.name })}>
                      <ShieldCheck aria-hidden />
                      {t('guardrails.edit')}
                    </Button>
                  )}
                </dd>
              </dl>
            </CardContent>
            <EditOrganizationDialog organization={o} open={editOrg} onOpenChange={setEditOrg} />
          </Card>
        )}
      </QueryState>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 className="text-lg font-semibold">{t('projects.title')}</h2>
          <p className="text-muted-foreground text-sm">{t('projects.description')}</p>
        </div>
        {isOrgAdmin && (
          <Button
            onClick={() => {
              setEditing(undefined)
              setProjectOpen(true)
            }}
          >
            <Plus aria-hidden />
            {t('projects.add')}
          </Button>
        )}
      </div>
      <QueryState query={projects}>
        {(list) =>
          list.length === 0 ? (
            <EmptyState icon={FolderKanban} title={t('projects.empty')} />
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t('projects.field.name')}</TableHead>
                  <TableHead>{t('projects.field.slug')}</TableHead>
                  <TableHead>{t('projects.field.description')}</TableHead>
                  <TableHead>{t('org.field.status')}</TableHead>
                  <TableHead className="w-10">
                    <span className="sr-only">{t('common.actions')}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((p) => (
                  <TableRow key={p.id}>
                    <TableCell className="font-medium">
                      {p.name}
                      {p.is_default && (
                        <StatusBadge tone="info" className="ml-2">
                          {t('common.default')}
                        </StatusBadge>
                      )}
                    </TableCell>
                    <TableCell className="font-mono text-xs">{p.slug}</TableCell>
                    <TableCell className="text-muted-foreground max-w-80 truncate">{p.description || '—'}</TableCell>
                    <TableCell>
                      <StatusBadge tone={p.status === 'active' ? 'success' : 'neutral'}>{t(`projects.status.${p.status}`)}</StatusBadge>
                    </TableCell>
                    <TableCell>
                      {isOrgAdmin && p.status === 'active' && (
                        <DropdownMenu>
                          <DropdownMenuTrigger asChild>
                            <Button variant="ghost" size="icon-sm" aria-label={t('common.actionsFor', { name: p.name })}>
                              <MoreHorizontal aria-hidden />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent align="end">
                            <DropdownMenuItem
                              onSelect={() => {
                                setEditing(p)
                                setProjectOpen(true)
                              }}
                            >
                              <Pencil aria-hidden />
                              {t('common.edit')}
                            </DropdownMenuItem>
                            <DropdownMenuItem onSelect={() => setLimitsOf({ level: 'project', orgId, projectId: p.id, name: p.name })}>
                              <Gauge aria-hidden />
                              {t('limits.edit')}
                            </DropdownMenuItem>
                            <DropdownMenuItem onSelect={() => setLoggingOf({ level: 'project', orgId, projectId: p.id, name: p.name })}>
                              <FileText aria-hidden />
                              {t('logging.edit')}
                            </DropdownMenuItem>
                            <DropdownMenuItem onSelect={() => setGuardrailsOf({ level: 'project', orgId, projectId: p.id, name: p.name })}>
                              <ShieldCheck aria-hidden />
                              {t('guardrails.edit')}
                            </DropdownMenuItem>
                            {!p.is_default && (
                              <DropdownMenuItem variant="destructive" onSelect={() => setArchiving(p)}>
                                <Archive aria-hidden />
                                {t('projects.archive')}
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
          )
        }
      </QueryState>
      <ProjectDialog orgId={orgId} project={editing} open={projectOpen} onOpenChange={setProjectOpen} />
      {limitsOf && <LimitsDialog target={limitsOf} open onOpenChange={(o) => !o && setLimitsOf(null)} />}
      {loggingOf && <LoggingPolicyDialog target={loggingOf} open onOpenChange={(o) => !o && setLoggingOf(null)} />}
      {guardrailsOf && <GuardrailsDialog target={guardrailsOf} open onOpenChange={(o) => !o && setGuardrailsOf(null)} />}
      <ConfirmDialog
        open={archiving !== null}
        onOpenChange={(o) => !o && setArchiving(null)}
        title={t('projects.archiveTitle', { name: archiving?.name ?? '' })}
        description={t('projects.archiveDescription')}
        confirmLabel={t('projects.archive')}
        onConfirm={() => archiving && archive.mutate(archiving)}
      />
    </>
  )
}

/** Every organization of the installation: create, enable, disable (ADR-0009). */
function AllOrganizations() {
  const { t } = useTranslation()
  const orgs = useOrganizations()
  const [creating, setCreating] = useState(false)
  const [toggling, setToggling] = useState<Organization | null>(null)
  const [domainsOf, setDomainsOf] = useState<Organization | null>(null)
  const [nominatingFor, setNominatingFor] = useState<Organization | null>(null)

  const toggle = useAction({
    invalidate: [keys.organizations, ['me']],
    success: t('org.statusChanged'),
    run: async (o: Organization) => {
      const path = { org_id: o.id }
      const cur = await call(adminApi.GET('/organizations/{org_id}', { params: { path } }))
      return call(
        adminApi.PATCH('/organizations/{org_id}', {
          params: { path, header: { 'If-Match': etagOf(cur.response) } },
          headers: MERGE_PATCH,
          body: { status: o.status === 'active' ? 'disabled' : 'active' },
        }),
      )
    },
  })

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('org.all.title')}</CardTitle>
        <CardDescription>{t('org.all.description')}</CardDescription>
        <CardAction>
          <Button size="sm" onClick={() => setCreating(true)}>
            <Plus aria-hidden />
            {t('org.create.title')}
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent>
        <QueryState query={orgs}>
          {(list) => (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{t('org.field.name')}</TableHead>
                  <TableHead>{t('org.field.slug')}</TableHead>
                  <TableHead>{t('org.field.domains')}</TableHead>
                  <TableHead>{t('org.field.active')}</TableHead>
                  <TableHead className="w-10">
                    <span className="sr-only">{t('common.actions')}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((o) => (
                  <TableRow key={o.id}>
                    <TableCell className="font-medium">
                      {o.name}
                      {o.is_default && (
                        <StatusBadge tone="info" className="ml-2">
                          {t('common.default')}
                        </StatusBadge>
                      )}
                    </TableCell>
                    <TableCell className="font-mono text-xs">{o.slug}</TableCell>
                    <TableCell className="text-muted-foreground text-xs">
                      <div className="flex items-center gap-1">
                        <span className="truncate">{o.allowed_email_domains?.join(', ') || '—'}</span>
                        <Button variant="ghost" size="icon-sm" aria-label={t('org.domains.editFor', { name: o.name })} onClick={() => setDomainsOf(o)}>
                          <Pencil aria-hidden />
                        </Button>
                      </div>
                    </TableCell>
                    <TableCell>
                      <Switch
                        checked={o.status === 'active'}
                        aria-label={t('org.toggle', { name: o.name })}
                        onCheckedChange={() => setToggling(o)}
                      />
                    </TableCell>
                    <TableCell>
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        aria-label={t('org.nominate.title', { name: o.name })}
                        title={t('org.nominate.title', { name: o.name })}
                        onClick={() => setNominatingFor(o)}
                      >
                        <UserCog aria-hidden />
                      </Button>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </QueryState>
      </CardContent>
      <CreateOrganizationDialog open={creating} onOpenChange={setCreating} />
      {nominatingFor && <NominateAdminDialog organization={nominatingFor} open onOpenChange={(o) => !o && setNominatingFor(null)} />}
      {domainsOf && <EmailDomainsDialog organization={domainsOf} open onOpenChange={(o) => !o && setDomainsOf(null)} />}
      <ConfirmDialog
        open={toggling !== null}
        onOpenChange={(o) => !o && setToggling(null)}
        title={toggling?.status === 'active' ? t('org.disableTitle', { name: toggling.name }) : t('org.enableTitle', { name: toggling?.name ?? '' })}
        description={toggling?.status === 'active' ? t('org.disableDescription') : t('org.enableDescription')}
        confirmLabel={toggling?.status === 'active' ? t('org.disable') : t('org.enable')}
        destructive={toggling?.status === 'active'}
        onConfirm={() => toggling && toggle.mutate(toggling)}
      />
    </Card>
  )
}
